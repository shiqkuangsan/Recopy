use sqlx::{QueryBuilder, Sqlite, SqlitePool};
use uuid::Uuid;

use super::models::{ClipboardItem, NewClipboardItem};

/// Columns of a list entry (ClipboardItem): bounded text previews, no thumbnail blob.
macro_rules! item_columns {
    () => {
        "id, content_type, CASE WHEN content_type IN ('plain_text', 'rich_text', 'file') THEN substr(plain_text, 1, 1024) ELSE plain_text END AS plain_text, image_path, file_path, file_name, source_app, source_app_name, content_size, content_hash, is_favorited, created_at, updated_at, note_title, file_kind, CASE WHEN file_paths IS NULL THEN 1 ELSE json_array_length(file_paths) END AS file_count"
    };
}

/// The image filter lists clipboard images and image files alike. Spelled exactly like
/// the partial index in migration 010, which the planner matches by expression.
macro_rules! image_condition {
    () => {
        "(content_type = 'image' OR (content_type = 'file' AND file_kind = 'image'))"
    };
}

/// Insert a new clipboard item (transactional).
pub async fn insert_item(
    pool: &SqlitePool,
    item: &NewClipboardItem,
) -> Result<String, sqlx::Error> {
    let id = Uuid::new_v4().to_string();

    let mut tx = pool.begin().await?;

    sqlx::query(
        "INSERT INTO clipboard_items (id, content_type, plain_text, rich_content, image_path, file_path, file_name, source_app, source_app_name, content_size, content_hash, file_kind, file_paths, snapshot_dir, pixel_hash)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(item.content_type.as_str())
    .bind(&item.plain_text)
    .bind(&item.rich_content)
    .bind(&item.image_path)
    .bind(&item.file_path)
    .bind(item.file_name.as_deref().unwrap_or(""))
    .bind(&item.source_app)
    .bind(&item.source_app_name)
    .bind(item.content_size)
    .bind(&item.content_hash)
    .bind(&item.extras.file_kind)
    .bind(&item.extras.file_paths)
    .bind(&item.extras.snapshot_dir)
    .bind(&item.extras.pixel_hash)
    .execute(&mut *tx)
    .await?;

    if let Some(thumbnail) = &item.thumbnail {
        sqlx::query("INSERT INTO item_thumbnails (item_id, data) VALUES (?, ?)")
            .bind(&id)
            .bind(thumbnail)
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;

    Ok(id)
}

/// Check if a clipboard item with the given hash already exists.
/// If so, bump its updated_at and return its id.
pub async fn find_and_bump_by_hash(
    pool: &SqlitePool,
    hash: &str,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(String,)> = sqlx::query_as(
        "UPDATE clipboard_items SET updated_at = datetime('now') WHERE content_hash = ? RETURNING id",
    )
    .bind(hash)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|(id,)| id))
}

/// Items with this content that keep copies of their files, and where.
pub async fn get_snapshots_by_hash(
    pool: &SqlitePool,
    hash: &str,
) -> Result<Vec<(String, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, snapshot_dir FROM clipboard_items
         WHERE content_hash = ? AND snapshot_dir IS NOT NULL",
    )
    .bind(hash)
    .fetch_all(pool)
    .await
}

/// A referenced file may have been edited since it was first copied.
pub async fn update_file_facts(
    pool: &SqlitePool,
    id: &str,
    kind: &str,
    size: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE clipboard_items SET file_kind = ?, content_size = ? WHERE id = ?")
        .bind(kind)
        .bind(size)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Give an item an identity nothing else can have, so that no new copy is merged into it.
pub async fn release_hash(pool: &SqlitePool, id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE clipboard_items SET content_hash = content_hash || ':' || id WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Reuse an exact legacy record without rewriting its hash, favorites, or metadata.
/// Legacy hashes covered only content bytes, so type and rich bytes must also match.
pub async fn find_and_bump_legacy(
    pool: &SqlitePool,
    hash: &str,
    kind: &str,
    rich: Option<&[u8]>,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(String,)> = sqlx::query_as(
        "UPDATE clipboard_items SET updated_at = datetime('now')
         WHERE id = (SELECT id FROM clipboard_items WHERE content_hash = ?
           AND content_type = ? AND rich_content IS ?
           AND (content_type != 'image' OR image_path IS NOT NULL)
           ORDER BY updated_at DESC, id DESC LIMIT 1) RETURNING id",
    )
    .bind(hash)
    .bind(kind)
    .bind(rich)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id,)| id))
}

/// Get clipboard items with optional type filter, ordered by updated_at desc.
/// Returns bounded text previews and excludes thumbnail blobs for fast IPC transfer.
/// Full text remains available through detail and paste queries; links stay intact.
pub async fn get_items(
    pool: &SqlitePool,
    content_type: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<ClipboardItem>, sqlx::Error> {
    let query = match content_type {
        None => sqlx::query_as(concat!(
            "SELECT ",
            item_columns!(),
            " FROM clipboard_items ORDER BY updated_at DESC, id DESC LIMIT ? OFFSET ?"
        )),
        Some("image") => sqlx::query_as(concat!(
            "SELECT ",
            item_columns!(),
            " FROM clipboard_items WHERE ",
            image_condition!(),
            " ORDER BY updated_at DESC, id DESC LIMIT ? OFFSET ?"
        )),
        Some(ct) => sqlx::query_as(concat!(
            "SELECT ",
            item_columns!(),
            " FROM clipboard_items WHERE content_type = ? ORDER BY updated_at DESC, id DESC LIMIT ? OFFSET ?"
        ))
        .bind(ct),
    };
    query.bind(limit).bind(offset).fetch_all(pool).await
}

/// One row in the same shape as get_items, so the panel can merge a single change
/// instead of reloading its whole page.
pub async fn get_list_item(
    pool: &SqlitePool,
    id: &str,
) -> Result<Option<ClipboardItem>, sqlx::Error> {
    sqlx::query_as(concat!(
        "SELECT ",
        item_columns!(),
        " FROM clipboard_items WHERE id = ?"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Get a single clipboard item by id.
pub async fn get_item_by_id(
    pool: &SqlitePool,
    id: &str,
) -> Result<
    Option<(
        String,
        String,
        Option<Vec<u8>>,
        Option<String>,
        Option<String>,
    )>,
    sqlx::Error,
> {
    sqlx::query_as(
        "SELECT content_type, plain_text, rich_content, image_path, file_path FROM clipboard_items WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Get full item detail for preview (includes rich_content as UTF-8 string).
pub async fn get_item_detail(
    pool: &SqlitePool,
    id: &str,
) -> Result<
    Option<(
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
        String,
    )>,
    sqlx::Error,
> {
    // Query rich_content as raw bytes, then convert in the caller
    #[allow(clippy::type_complexity)]
    let row: Option<(
        String,
        String,
        Option<Vec<u8>>,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
        String,
    )> = sqlx::query_as(
        "SELECT content_type, plain_text, rich_content, image_path, file_path, file_name, content_size, note_title
         FROM clipboard_items WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|(ct, pt, rc, ip, fp, fn_, cs, note_title)| {
        let rich_str = rc.map(|bytes| String::from_utf8_lossy(&bytes).to_string());
        (ct, pt, rich_str, ip, fp, fn_, cs, note_title)
    }))
}

/// Where the files of one item are.
#[derive(Debug, Clone, Default, sqlx::FromRow)]
pub struct FileLocation {
    pub content_type: String,
    pub image_path: Option<String>,
    pub file_path: Option<String>,
    pub file_name: String,
    pub file_kind: String,
    pub file_paths: Option<String>,
    pub snapshot_dir: Option<String>,
}

pub async fn get_file_location(
    pool: &SqlitePool,
    id: &str,
) -> Result<Option<FileLocation>, sqlx::Error> {
    sqlx::query_as(
        "SELECT content_type, image_path, file_path, file_name, file_kind, file_paths, snapshot_dir
         FROM clipboard_items WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Refresh the item showing exactly these pixels, if there is one.
pub async fn find_and_bump_by_pixels(
    pool: &SqlitePool,
    pixel_hash: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "UPDATE clipboard_items SET updated_at = datetime('now')
         WHERE id = (SELECT id FROM clipboard_items
           WHERE pixel_hash = ? AND content_type = 'image' AND image_path IS NOT NULL
           ORDER BY updated_at DESC, id DESC LIMIT 1) RETURNING id",
    )
    .bind(pixel_hash)
    .fetch_optional(pool)
    .await
}

/// Fill in `file_kind` for rows written before it existed. Goes by name alone: most of
/// their files are gone, and touching the rest could wake a network volume.
pub async fn backfill_file_kinds(
    pool: &SqlitePool,
    classify: impl Fn(&str) -> &'static str,
) -> Result<usize, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, COALESCE(NULLIF(file_name, ''), file_path, '') FROM clipboard_items
         WHERE content_type = 'file' AND file_kind = ''",
    )
    .fetch_all(pool)
    .await?;
    let mut tx = pool.begin().await?;
    for (id, name) in &rows {
        sqlx::query("UPDATE clipboard_items SET file_kind = ? WHERE id = ?")
            .bind(classify(name))
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(rows.len())
}

/// Files and directories on disk that belong to one item and go away with it.
pub async fn get_owned_paths_by_id(
    pool: &SqlitePool,
    id: &str,
) -> Result<Vec<String>, sqlx::Error> {
    let row: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT image_path, snapshot_dir FROM clipboard_items WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(row
        .map(|(image, snapshot)| image.into_iter().chain(snapshot).collect())
        .unwrap_or_default())
}

/// Owned paths of all non-favorited items (used before clear_history).
pub async fn get_non_favorited_owned_paths(pool: &SqlitePool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT image_path FROM clipboard_items WHERE is_favorited = 0 AND image_path IS NOT NULL
         UNION ALL
         SELECT snapshot_dir FROM clipboard_items WHERE is_favorited = 0 AND snapshot_dir IS NOT NULL",
    )
    .fetch_all(pool)
    .await
}

/// Selects the count-policy overflow rows by id: an `id NOT IN (newest N)` filter
/// reads image_path (stored after the BLOBs) for every non-favorited row.
pub(crate) const RETENTION_COUNT_IMAGE_PATHS_SQL: &str = "SELECT image_path FROM clipboard_items
     WHERE id IN (
           SELECT id FROM clipboard_items
           WHERE is_favorited = 0
           ORDER BY updated_at DESC, id DESC
           LIMIT -1 OFFSET ?
       )
       AND image_path IS NOT NULL";

const RETENTION_COUNT_SNAPSHOTS_SQL: &str = "SELECT snapshot_dir FROM clipboard_items
     WHERE id IN (
           SELECT id FROM clipboard_items
           WHERE is_favorited = 0
           ORDER BY updated_at DESC, id DESC
           LIMIT -1 OFFSET ?
       )
       AND snapshot_dir IS NOT NULL";

/// Not favorited, and neither copied nor used from Recopy in the last `-?1` days.
macro_rules! expired_condition {
    () => {
        "is_favorited = 0
         AND updated_at < datetime('now', ?1 || ' days')
         AND last_used_at < datetime('now', ?1 || ' days')"
    };
}

pub(crate) const RETENTION_DAYS_IMAGE_PATHS_SQL: &str = concat!(
    "SELECT image_path FROM clipboard_items WHERE ",
    expired_condition!(),
    " AND image_path IS NOT NULL"
);

const RETENTION_DAYS_SNAPSHOTS_SQL: &str = concat!(
    "SELECT snapshot_dir FROM clipboard_items WHERE ",
    expired_condition!(),
    " AND snapshot_dir IS NOT NULL"
);

pub(crate) const RETENTION_DAYS_DELETE_SQL: &str =
    concat!("DELETE FROM clipboard_items WHERE ", expired_condition!());

/// Record that an item was pasted or copied from Recopy.
pub async fn mark_used(pool: &SqlitePool, id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE clipboard_items SET last_used_at = datetime('now') WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Owned paths of the items that the given retention policy would remove.
pub async fn get_retention_overflow_owned_paths(
    pool: &SqlitePool,
    policy: &str,
    days: i64,
    count: i64,
) -> Result<Vec<String>, sqlx::Error> {
    // Images and snapshots are separate queries so that each keeps its index.
    let (sql, bind) = match policy {
        "days" if days > 0 => (
            [RETENTION_DAYS_IMAGE_PATHS_SQL, RETENTION_DAYS_SNAPSHOTS_SQL],
            -days,
        ),
        "count" if count > 0 => (
            [
                RETENTION_COUNT_IMAGE_PATHS_SQL,
                RETENTION_COUNT_SNAPSHOTS_SQL,
            ],
            count,
        ),
        _ => return Ok(vec![]),
    };
    let mut paths = Vec::new();
    for sql in sql {
        let rows: Vec<String> = sqlx::query_scalar(sql).bind(bind).fetch_all(pool).await?;
        paths.extend(rows);
    }
    Ok(paths)
}

/// Every owned path currently referenced in the database.
pub async fn get_all_owned_paths(pool: &SqlitePool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT image_path FROM clipboard_items WHERE image_path IS NOT NULL
         UNION ALL
         SELECT snapshot_dir FROM clipboard_items WHERE snapshot_dir IS NOT NULL",
    )
    .fetch_all(pool)
    .await
}

/// Delete a clipboard item (transactional).
pub async fn delete_item(pool: &SqlitePool, id: &str) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;

    sqlx::query("DELETE FROM clipboard_items WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    Ok(())
}

/// Search clipboard items using fuzzy token matching.
/// Returns bounded text previews and excludes thumbnail blobs for fast IPC transfer.
/// Full text remains available through detail and paste queries; links stay intact.
pub async fn search_items(
    pool: &SqlitePool,
    query: &str,
    content_type: Option<&str>,
    limit: i64,
    favorites_only: bool,
) -> Result<Vec<ClipboardItem>, sqlx::Error> {
    search_items_like(pool, query, content_type, limit, favorites_only).await
}

fn fuzzy_like_pattern(token: &str) -> String {
    let mut pattern = String::from("%");
    for ch in token.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(ch);
        pattern.push('%');
    }
    pattern
}

fn literal_like_pattern(value: &str) -> String {
    let mut pattern = String::from("%");
    for ch in value.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    pattern
}

/// Fuzzy search using LIKE with multi-token AND matching.
/// Returns bounded text previews and excludes thumbnail blobs for fast IPC transfer.
/// Full text remains available through detail and paste queries; links stay intact.
async fn search_items_like(
    pool: &SqlitePool,
    query: &str,
    content_type: Option<&str>,
    limit: i64,
    favorites_only: bool,
) -> Result<Vec<ClipboardItem>, sqlx::Error> {
    let tokens: Vec<&str> = query.split_whitespace().filter(|t| !t.is_empty()).collect();
    if tokens.is_empty() {
        return Ok(vec![]);
    }

    let exact_pattern = literal_like_pattern(query.trim());
    let ordered_pattern = fuzzy_like_pattern(&tokens.join(""));
    // Build per-token conditions: each token must match at least one searchable field
    let mut binds = Vec::new();
    for token in &tokens {
        let pattern = fuzzy_like_pattern(token);
        binds.push(pattern);
    }

    let mut q = QueryBuilder::<Sqlite>::new(concat!(
        "SELECT ",
        item_columns!(),
        " FROM clipboard_items WHERE "
    ));

    // Each token can match either user metadata or the original searchable fields.
    for (index, pattern) in binds.iter().enumerate() {
        if index > 0 {
            q.push(" AND ");
        }
        q.push("(note_title LIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '\\' OR plain_text LIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '\\' OR file_name LIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '\\' OR source_app_name LIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '\\')");
    }
    match content_type {
        Some("image") => {
            q.push(concat!(" AND ", image_condition!()));
        }
        Some(ct) => {
            q.push(" AND content_type = ").push_bind(ct);
        }
        None => {}
    }
    if favorites_only {
        q.push(" AND is_favorited = 1");
    }

    q.push(" ORDER BY CASE WHEN note_title = ")
        .push_bind(query.trim())
        .push(" COLLATE NOCASE THEN -2 WHEN note_title LIKE ")
        .push_bind(&exact_pattern)
        .push(" ESCAPE '\\' THEN -1 WHEN (plain_text LIKE ")
        .push_bind(&exact_pattern)
        .push(" ESCAPE '\\' OR file_name LIKE ")
        .push_bind(&exact_pattern)
        .push(" ESCAPE '\\' OR source_app_name LIKE ")
        .push_bind(&exact_pattern)
        .push(" ESCAPE '\\') THEN 0 WHEN (plain_text LIKE ")
        .push_bind(&ordered_pattern)
        .push(" ESCAPE '\\' OR file_name LIKE ")
        .push_bind(&ordered_pattern)
        .push(" ESCAPE '\\' OR source_app_name LIKE ")
        .push_bind(&ordered_pattern)
        .push(" ESCAPE '\\') THEN 1 ELSE 2 END, updated_at DESC, id DESC LIMIT ")
        .push_bind(limit);

    q.build_query_as().fetch_all(pool).await
}

/// Get the thumbnail blob for a single item. Rows written by an older build keep
/// theirs inline until `move_inline_thumbnails` reaches them.
pub async fn get_thumbnail(pool: &SqlitePool, id: &str) -> Result<Option<Vec<u8>>, sqlx::Error> {
    let row: (Option<Vec<u8>>,) = sqlx::query_as(
        "SELECT COALESCE(
             (SELECT data FROM item_thumbnails WHERE item_id = ?1),
             (SELECT thumbnail FROM clipboard_items WHERE id = ?1))",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

/// Whether a thumbnail is stored, without reading it.
pub async fn has_thumbnail(pool: &SqlitePool, id: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM item_thumbnails WHERE item_id = ?1)
             OR EXISTS(SELECT 1 FROM clipboard_items WHERE id = ?1 AND thumbnail IS NOT NULL)",
    )
    .bind(id)
    .fetch_one(pool)
    .await
}

/// Store the thumbnail of an existing clipboard item; a deleted item is a no-op.
pub async fn update_thumbnail(
    pool: &SqlitePool,
    id: &str,
    thumbnail: &[u8],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO item_thumbnails (item_id, data)
         SELECT id, ? FROM clipboard_items WHERE id = ?
         ON CONFLICT(item_id) DO UPDATE SET data = excluded.data",
    )
    .bind(thumbnail)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

// ---- Storage maintenance ----

/// Rows per transaction: short enough that a capture never waits noticeably.
const THUMBNAIL_MOVE_BATCH: usize = 100;

/// Move thumbnails still stored inside clipboard_items (written before migration 009,
/// or by an older build since) into item_thumbnails. Each batch commits on its own,
/// so an interrupted run resumes on the next start. Returns the number moved.
pub async fn move_inline_thumbnails(pool: &SqlitePool) -> Result<usize, sqlx::Error> {
    let ids: Vec<(String,)> =
        sqlx::query_as("SELECT id FROM clipboard_items WHERE thumbnail IS NOT NULL")
            .fetch_all(pool)
            .await?;
    if ids.len() >= COMPACT_MIN_MOVED {
        // Before the first batch: quitting at any point after it still leaves the note.
        set_setting(pool, COMPACT_PENDING, "true").await?;
    }

    for batch in ids.chunks(THUMBNAIL_MOVE_BATCH) {
        let mut tx = pool.begin().await?;
        for (id,) in batch {
            sqlx::query(
                "INSERT INTO item_thumbnails (item_id, data)
                 SELECT id, thumbnail FROM clipboard_items
                 WHERE id = ? AND thumbnail IS NOT NULL
                 ON CONFLICT(item_id) DO NOTHING",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?;
            sqlx::query("UPDATE clipboard_items SET thumbnail = NULL WHERE id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
    }

    Ok(ids.len())
}

/// Rebuild the file only when it is worth it: at least this much free space...
const COMPACT_MIN_FREE_BYTES: i64 = 32 * 1024 * 1024;
/// ...making up at least one page in this many.
const COMPACT_MIN_FREE_RATIO: i64 = 4;
/// Moving this many thumbnails (~10 MB) also leaves the rows scattered. The moved blobs
/// reuse the pages they free, so the free-space test alone would miss it.
const COMPACT_MIN_MOVED: usize = 200;
/// Settings key noting such a move until the rebuild succeeds, so that quitting in
/// between only postpones it.
const COMPACT_PENDING: &str = "compact_pending";

/// Defragment the database once deletions have left it mostly holes, or moved thumbnails
/// have spread its rows out: scattered rows turn every cold read into random I/O. Readers
/// keep working; writers wait on `busy_timeout`. Returns the bytes released, if it ran.
pub async fn compact_if_fragmented(pool: &SqlitePool) -> Result<Option<i64>, sqlx::Error> {
    let (page_size, pages, free): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT page_size FROM pragma_page_size),
                (SELECT page_count FROM pragma_page_count),
                (SELECT freelist_count FROM pragma_freelist_count)",
    )
    .fetch_one(pool)
    .await?;
    let mostly_holes =
        free * page_size >= COMPACT_MIN_FREE_BYTES && free * COMPACT_MIN_FREE_RATIO >= pages;
    if !mostly_holes && get_setting(pool, COMPACT_PENDING).await?.is_none() {
        return Ok(None);
    }

    sqlx::query("VACUUM").execute(pool).await?;
    sqlx::query("DELETE FROM settings WHERE key = ?")
        .bind(COMPACT_PENDING)
        .execute(pool)
        .await?;
    // The rebuild went through the WAL; hand that disk space back as well.
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(pool)
        .await?;
    Ok(Some(free * page_size))
}

/// Pull the pages a search scans back into the OS cache. Called when the panel opens,
/// so a disk read after hours of idling happens before the user finishes typing.
pub async fn prewarm_search(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    // pixel_hash is the last column: reaching it reads each whole row.
    sqlx::query("SELECT count(*) FROM clipboard_items WHERE +pixel_hash = char(1)")
        .execute(pool)
        .await?;
    Ok(())
}

// ---- Favorites ----

/// Get all favorited items, optionally filtered by content type.
/// Returns bounded text previews and excludes thumbnail blobs for fast IPC transfer.
/// Full text remains available through detail and paste queries; links stay intact.
pub async fn get_favorited_items(
    pool: &SqlitePool,
    content_type: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<ClipboardItem>, sqlx::Error> {
    let query = match content_type {
        None => sqlx::query_as(concat!(
            "SELECT ",
            item_columns!(),
            " FROM clipboard_items WHERE is_favorited = 1 ORDER BY updated_at DESC, id DESC LIMIT ? OFFSET ?"
        )),
        Some("image") => sqlx::query_as(concat!(
            "SELECT ",
            item_columns!(),
            " FROM clipboard_items WHERE is_favorited = 1 AND ",
            image_condition!(),
            " ORDER BY updated_at DESC, id DESC LIMIT ? OFFSET ?"
        )),
        Some(ct) => sqlx::query_as(concat!(
            "SELECT ",
            item_columns!(),
            " FROM clipboard_items WHERE is_favorited = 1 AND content_type = ? ORDER BY updated_at DESC, id DESC LIMIT ? OFFSET ?"
        ))
        .bind(ct),
    };
    query.bind(limit).bind(offset).fetch_all(pool).await
}

/// Update only user metadata; clipboard content, hashes and recency stay unchanged.
pub async fn update_note_title(
    pool: &SqlitePool,
    id: &str,
    title: &str,
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query("UPDATE clipboard_items SET note_title = ? WHERE id = ?")
        .bind(title)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() == 1)
}

// ---- Settings ----

/// Get a setting value by key.
pub async fn get_setting(pool: &SqlitePool, key: &str) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(String,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|r| r.0))
}

/// Get all settings as key-value pairs.
pub async fn get_all_settings(pool: &SqlitePool) -> Result<Vec<(String, String)>, sqlx::Error> {
    sqlx::query_as("SELECT key, value FROM settings ORDER BY key")
        .fetch_all(pool)
        .await
}

/// Set a setting value (upsert).
pub async fn set_setting(pool: &SqlitePool, key: &str, value: &str) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
        .bind(key)
        .bind(value)
        .execute(pool)
        .await?;
    Ok(())
}

/// Clear all non-favorited clipboard items (transactional).
pub async fn clear_history(pool: &SqlitePool) -> Result<i64, sqlx::Error> {
    let mut tx = pool.begin().await?;

    sqlx::query(
        "DELETE FROM item_groups WHERE item_id IN (SELECT id FROM clipboard_items WHERE is_favorited = 0)",
    )
    .execute(&mut *tx)
    .await?;

    let result = sqlx::query("DELETE FROM clipboard_items WHERE is_favorited = 0")
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    Ok(result.rows_affected() as i64)
}

/// Cleanup old items by retention policy (days or count). Preserves favorites. Transactional.
pub async fn cleanup_by_retention(
    pool: &SqlitePool,
    policy: &str,
    days: i64,
    count: i64,
) -> Result<i64, sqlx::Error> {
    match policy {
        "days" if days > 0 => {
            let mut tx = pool.begin().await?;
            let days_str = format!("-{}", days);

            sqlx::query(concat!(
                "DELETE FROM item_groups WHERE item_id IN (SELECT id FROM clipboard_items WHERE ",
                expired_condition!(),
                ")"
            ))
            .bind(&days_str)
            .execute(&mut *tx)
            .await?;

            let result = sqlx::query(RETENTION_DAYS_DELETE_SQL)
                .bind(&days_str)
                .execute(&mut *tx)
                .await?;

            tx.commit().await?;

            Ok(result.rows_affected() as i64)
        }
        "count" if count > 0 => {
            let mut tx = pool.begin().await?;

            sqlx::query(
                "DELETE FROM item_groups WHERE item_id IN (
                    SELECT id FROM clipboard_items
                    WHERE is_favorited = 0
                    ORDER BY updated_at DESC, id DESC
                    LIMIT -1 OFFSET ?
                )",
            )
            .bind(count)
            .execute(&mut *tx)
            .await?;

            let result = sqlx::query(
                "DELETE FROM clipboard_items WHERE is_favorited = 0 AND id NOT IN (
                    SELECT id FROM clipboard_items
                    WHERE is_favorited = 0
                    ORDER BY updated_at DESC, id DESC
                    LIMIT ?
                )",
            )
            .bind(count)
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;

            Ok(result.rows_affected() as i64)
        }
        _ => Ok(0), // "unlimited" or invalid - no cleanup
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{models::ContentType, test_pool};

    #[tokio::test]
    async fn list_payloads_are_bounded_but_search_and_detail_use_full_text() {
        let pool = test_pool().await;
        let full_text = format!("{}needle-at-end", "中🙂".repeat(2000));
        let item = NewClipboardItem {
            content_type: ContentType::PlainText,
            plain_text: full_text.clone(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: String::new(),
            source_app_name: String::new(),
            content_size: full_text.len() as i64,
            content_hash: "large-text".into(),
            extras: Default::default(),
        };
        let id = insert_item(&pool, &item).await.unwrap();
        sqlx::query("UPDATE clipboard_items SET is_favorited = 1 WHERE id = ?")
            .bind(&id)
            .execute(&pool)
            .await
            .unwrap();
        for rows in [
            get_items(&pool, None, 10, 0).await.unwrap(),
            get_favorited_items(&pool, None, 10, 0).await.unwrap(),
            search_items(&pool, "needle-at-end", None, 10, false)
                .await
                .unwrap(),
        ] {
            assert_eq!(rows.len(), 1);
            assert_eq!(
                rows[0].plain_text,
                full_text.chars().take(1024).collect::<String>()
            );
            assert_eq!(rows[0].content_size, full_text.len() as i64);
        }
        assert_eq!(
            get_item_by_id(&pool, &id).await.unwrap().unwrap().1,
            full_text
        );
        assert_eq!(
            get_item_detail(&pool, &id).await.unwrap().unwrap().1,
            full_text
        );
        let url = format!("https://example.com/{}", "a".repeat(2000));
        let link = NewClipboardItem {
            content_type: ContentType::Link,
            plain_text: url.clone(),
            content_hash: "long-link".into(),
            ..item
        };
        insert_item(&pool, &link).await.unwrap();
        assert_eq!(
            get_items(&pool, Some("link"), 10, 0).await.unwrap()[0].plain_text,
            url
        );
    }

    #[tokio::test]
    async fn test_insert_and_get() {
        let pool = test_pool().await;

        let item = NewClipboardItem {
            content_type: ContentType::PlainText,
            plain_text: "Hello from test".into(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "com.test.app".into(),
            source_app_name: "TestApp".into(),
            content_size: 15,
            content_hash: "hash-test-1".into(),
            extras: Default::default(),
        };

        let id = insert_item(&pool, &item).await.unwrap();
        assert!(!id.is_empty());

        let items = get_items(&pool, None, 10, 0).await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].plain_text, "Hello from test");
        assert_eq!(items[0].source_app_name, "TestApp");
    }

    #[tokio::test]
    async fn test_dedup_by_hash() {
        let pool = test_pool().await;

        let item = NewClipboardItem {
            content_type: ContentType::PlainText,
            plain_text: "Duplicate content".into(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "".into(),
            source_app_name: "".into(),
            content_size: 17,
            content_hash: "same-hash".into(),
            extras: Default::default(),
        };

        let id1 = insert_item(&pool, &item).await.unwrap();

        // Second insert should be caught by dedup
        let existing = find_and_bump_by_hash(&pool, "same-hash").await.unwrap();
        assert_eq!(existing, Some(id1));
    }

    #[tokio::test]
    async fn test_dedup_bumps_updated_at() {
        let pool = test_pool().await;

        let item = NewClipboardItem {
            content_type: ContentType::PlainText,
            plain_text: "Bump test".into(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "".into(),
            source_app_name: "".into(),
            content_size: 9,
            content_hash: "bump-hash".into(),
            extras: Default::default(),
        };

        let id = insert_item(&pool, &item).await.unwrap();

        // Force updated_at to a known old date so we can detect the bump
        sqlx::query("UPDATE clipboard_items SET updated_at = '2000-01-01 00:00:00' WHERE id = ?")
            .bind(&id)
            .execute(&pool)
            .await
            .unwrap();

        let original_updated_at: (String,) =
            sqlx::query_as("SELECT updated_at FROM clipboard_items WHERE id = ?")
                .bind(&id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(original_updated_at.0, "2000-01-01 00:00:00");

        // Bump should update updated_at to current time
        let bumped = find_and_bump_by_hash(&pool, "bump-hash").await.unwrap();
        assert_eq!(bumped, Some(id.clone()));

        let new_updated_at: (String,) =
            sqlx::query_as("SELECT updated_at FROM clipboard_items WHERE id = ?")
                .bind(&id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            new_updated_at.0.as_str() > "2000-01-01 00:00:00",
            "updated_at should have been bumped from the old date, got: {}",
            new_updated_at.0
        );
    }

    #[tokio::test]
    async fn test_delete_item() {
        let pool = test_pool().await;

        let item = NewClipboardItem {
            content_type: ContentType::PlainText,
            plain_text: "To be deleted".into(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "".into(),
            source_app_name: "".into(),
            content_size: 13,
            content_hash: "delete-hash".into(),
            extras: Default::default(),
        };

        let id = insert_item(&pool, &item).await.unwrap();
        delete_item(&pool, &id).await.unwrap();

        let items = get_items(&pool, None, 10, 0).await.unwrap();
        assert_eq!(items.len(), 0);
    }

    #[tokio::test]
    async fn test_search_text_matching() {
        let pool = test_pool().await;

        for (i, text) in [
            "Hello World example",
            "支持中文搜索功能测试",
            "Rust programming",
        ]
        .iter()
        .enumerate()
        {
            let item = NewClipboardItem {
                content_type: ContentType::PlainText,
                plain_text: text.to_string(),
                rich_content: None,
                thumbnail: None,
                image_path: None,
                file_path: None,
                file_name: None,
                source_app: "".into(),
                source_app_name: "".into(),
                content_size: text.len() as i64,
                content_hash: format!("hash-{}", i),
                extras: Default::default(),
            };
            insert_item(&pool, &item).await.unwrap();
        }

        // English text search
        let results = search_items(&pool, "World", None, 10, false).await.unwrap();
        assert_eq!(results.len(), 1);
        assert!(results[0].plain_text.contains("World"));

        // Chinese text search
        let results = search_items(&pool, "中文搜", None, 10, false)
            .await
            .unwrap();
        assert_eq!(results.len(), 1);
        assert!(results[0].plain_text.contains("中文"));

        // Short query search
        let results = search_items(&pool, "Ru", None, 10, false).await.unwrap();
        assert_eq!(results.len(), 1);
        assert!(results[0].plain_text.contains("Rust"));

        // Type filter
        let results = search_items(&pool, "World", Some("image"), 10, false)
            .await
            .unwrap();
        assert_eq!(results.len(), 0);
    }

    #[tokio::test]
    async fn test_get_items_type_filter() {
        let pool = test_pool().await;

        let text_item = NewClipboardItem {
            content_type: ContentType::PlainText,
            plain_text: "text content".into(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "".into(),
            source_app_name: "".into(),
            content_size: 12,
            content_hash: "text-hash".into(),
            extras: Default::default(),
        };

        let image_item = NewClipboardItem {
            content_type: ContentType::Image,
            plain_text: "".into(),
            rich_content: None,
            thumbnail: Some(vec![1, 2, 3]),
            image_path: Some("/tmp/test.png".into()),
            file_path: None,
            file_name: None,
            source_app: "".into(),
            source_app_name: "".into(),
            content_size: 1024,
            content_hash: "image-hash".into(),
            extras: Default::default(),
        };

        insert_item(&pool, &text_item).await.unwrap();
        insert_item(&pool, &image_item).await.unwrap();

        let all = get_items(&pool, None, 10, 0).await.unwrap();
        assert_eq!(all.len(), 2);

        let text_only = get_items(&pool, Some("plain_text"), 10, 0).await.unwrap();
        assert_eq!(text_only.len(), 1);
        assert_eq!(text_only[0].content_type, "plain_text");

        let image_only = get_items(&pool, Some("image"), 10, 0).await.unwrap();
        assert_eq!(image_only.len(), 1);
        assert_eq!(image_only[0].content_type, "image");
    }

    #[tokio::test]
    async fn test_favorites() {
        let pool = test_pool().await;

        let item = NewClipboardItem {
            content_type: ContentType::PlainText,
            plain_text: "Favorite me".into(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "".into(),
            source_app_name: "".into(),
            content_size: 11,
            content_hash: "fav-hash".into(),
            extras: Default::default(),
        };
        let id = insert_item(&pool, &item).await.unwrap();

        // Not favorited initially
        let favs = get_favorited_items(&pool, None, 10, 0).await.unwrap();
        assert_eq!(favs.len(), 0);

        // Favorite it
        sqlx::query("UPDATE clipboard_items SET is_favorited = 1 WHERE id = ?")
            .bind(&id)
            .execute(&pool)
            .await
            .unwrap();

        let favs = get_favorited_items(&pool, None, 10, 0).await.unwrap();
        assert_eq!(favs.len(), 1);
        assert_eq!(favs[0].id, id);
    }

    #[tokio::test]
    async fn test_settings_crud() {
        let pool = test_pool().await;

        // Default settings should exist
        let shortcut = get_setting(&pool, "shortcut").await.unwrap();
        assert_eq!(shortcut, Some("CommandOrControl+Shift+V".to_string()));

        let theme = get_setting(&pool, "theme").await.unwrap();
        assert_eq!(theme, Some("system".to_string()));

        // Update setting
        set_setting(&pool, "theme", "light").await.unwrap();
        let theme = get_setting(&pool, "theme").await.unwrap();
        assert_eq!(theme, Some("light".to_string()));

        // Get all settings
        let all = get_all_settings(&pool).await.unwrap();
        assert!(all.len() >= 9); // 9 default settings

        // Non-existent key
        let none = get_setting(&pool, "nonexistent").await.unwrap();
        assert_eq!(none, None);

        // Insert new key
        set_setting(&pool, "custom_key", "custom_value")
            .await
            .unwrap();
        let val = get_setting(&pool, "custom_key").await.unwrap();
        assert_eq!(val, Some("custom_value".to_string()));
    }

    #[tokio::test]
    async fn test_clear_history_preserves_favorites() {
        let pool = test_pool().await;

        // Insert 3 items
        for i in 0..3 {
            let item = NewClipboardItem {
                content_type: ContentType::PlainText,
                plain_text: format!("Item {}", i),
                rich_content: None,
                thumbnail: None,
                image_path: None,
                file_path: None,
                file_name: None,
                source_app: "".into(),
                source_app_name: "".into(),
                content_size: 6,
                content_hash: format!("clear-hash-{}", i),
                extras: Default::default(),
            };
            insert_item(&pool, &item).await.unwrap();
        }

        // Favorite the first item
        let items = get_items(&pool, None, 10, 0).await.unwrap();
        sqlx::query("UPDATE clipboard_items SET is_favorited = 1 WHERE id = ?")
            .bind(&items[0].id)
            .execute(&pool)
            .await
            .unwrap();

        // Clear history
        let deleted = clear_history(&pool).await.unwrap();
        assert_eq!(deleted, 2); // 2 non-favorited items deleted

        // Only favorite remains
        let remaining = get_items(&pool, None, 10, 0).await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert!(remaining[0].is_favorited);
    }

    #[tokio::test]
    async fn test_cleanup_by_retention_count() {
        let pool = test_pool().await;

        // Insert 5 items with sequential timestamps
        for i in 0..5 {
            let item = NewClipboardItem {
                content_type: ContentType::PlainText,
                plain_text: format!("Retention item {}", i),
                rich_content: None,
                thumbnail: None,
                image_path: None,
                file_path: None,
                file_name: None,
                source_app: "".into(),
                source_app_name: "".into(),
                content_size: 16,
                content_hash: format!("ret-hash-{}", i),
                extras: Default::default(),
            };
            insert_item(&pool, &item).await.unwrap();
        }

        // Keep only 2 most recent
        let deleted = cleanup_by_retention(&pool, "count", 0, 2).await.unwrap();
        assert_eq!(deleted, 3);

        let remaining = get_items(&pool, None, 10, 0).await.unwrap();
        assert_eq!(remaining.len(), 2);
    }

    #[tokio::test]
    async fn retention_count_image_paths_cover_overflow_rows_only() {
        let pool = test_pool().await;

        // (image_path, updated_at, is_favorited)
        let rows = [
            (Some("/tmp/old.png"), "2026-01-01 00:00:00", false),
            (None, "2026-01-02 00:00:00", false),
            (Some("/tmp/favorite.png"), "2026-01-03 00:00:00", true),
            (Some("/tmp/new.png"), "2026-01-04 00:00:00", false),
        ];
        for (i, (image_path, updated_at, is_favorited)) in rows.into_iter().enumerate() {
            let item = NewClipboardItem {
                content_type: ContentType::Image,
                plain_text: "".into(),
                rich_content: None,
                thumbnail: None,
                image_path: image_path.map(Into::into),
                file_path: None,
                file_name: None,
                source_app: "".into(),
                source_app_name: "".into(),
                content_size: 1024,
                content_hash: format!("count-image-hash-{}", i),
                extras: Default::default(),
            };
            let id = insert_item(&pool, &item).await.unwrap();
            sqlx::query("UPDATE clipboard_items SET updated_at = ?, is_favorited = ? WHERE id = ?")
                .bind(updated_at)
                .bind(is_favorited)
                .bind(&id)
                .execute(&pool)
                .await
                .unwrap();
        }

        let paths = get_retention_overflow_owned_paths(&pool, "count", 0, 1)
            .await
            .unwrap();
        assert_eq!(paths, vec!["/tmp/old.png".to_string()]);

        let deleted = cleanup_by_retention(&pool, "count", 0, 1).await.unwrap();
        assert_eq!(deleted, 2);
        let remaining: Vec<Option<String>> = get_items(&pool, None, 10, 0)
            .await
            .unwrap()
            .into_iter()
            .map(|item| item.image_path)
            .collect();
        assert_eq!(remaining.len(), 2);
        assert!(remaining.contains(&Some("/tmp/new.png".into())));
        assert!(remaining.contains(&Some("/tmp/favorite.png".into())));
    }

    #[tokio::test]
    async fn test_cleanup_unlimited_noop() {
        let pool = test_pool().await;

        let item = NewClipboardItem {
            content_type: ContentType::PlainText,
            plain_text: "Keep me".into(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "".into(),
            source_app_name: "".into(),
            content_size: 7,
            content_hash: "noop-hash".into(),
            extras: Default::default(),
        };
        insert_item(&pool, &item).await.unwrap();

        let deleted = cleanup_by_retention(&pool, "unlimited", 0, 0)
            .await
            .unwrap();
        assert_eq!(deleted, 0);

        let remaining = get_items(&pool, None, 10, 0).await.unwrap();
        assert_eq!(remaining.len(), 1);
    }

    #[tokio::test]
    async fn test_cleanup_by_retention_days() {
        let pool = test_pool().await;

        // Insert 3 items
        for i in 0..3 {
            let item = NewClipboardItem {
                content_type: ContentType::PlainText,
                plain_text: format!("Old item {}", i),
                rich_content: None,
                thumbnail: None,
                image_path: None,
                file_path: None,
                file_name: None,
                source_app: "".into(),
                source_app_name: "".into(),
                content_size: 10,
                content_hash: format!("days-hash-{}", i),
                extras: Default::default(),
            };
            insert_item(&pool, &item).await.unwrap();
        }

        // Copied for the last time 60 days ago
        sqlx::query("UPDATE clipboard_items SET created_at = datetime('now', '-60 days'), updated_at = datetime('now', '-60 days')")
            .execute(&pool)
            .await
            .unwrap();

        // Insert 1 recent item (created_at defaults to now)
        let recent = NewClipboardItem {
            content_type: ContentType::PlainText,
            plain_text: "Recent item".into(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "".into(),
            source_app_name: "".into(),
            content_size: 11,
            content_hash: "days-hash-recent".into(),
            extras: Default::default(),
        };
        insert_item(&pool, &recent).await.unwrap();

        // Retain items from the last 30 days — the 3 old items should be deleted
        let deleted = cleanup_by_retention(&pool, "days", 30, 0).await.unwrap();
        assert_eq!(deleted, 3);

        let remaining = get_items(&pool, None, 10, 0).await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].plain_text, "Recent item");
    }

    #[tokio::test]
    async fn retention_by_days_goes_by_last_use() {
        let pool = test_pool().await;
        for id in ["unused", "copied", "pasted", "pasted-long-ago"] {
            sqlx::query(
                "INSERT INTO clipboard_items
                    (id, content_type, content_hash, image_path, created_at, updated_at)
                 VALUES (?1, 'image', ?1, ?1, datetime('now', '-60 days'), datetime('now', '-60 days'))",
            )
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        }
        find_and_bump_by_hash(&pool, "copied").await.unwrap();
        mark_used(&pool, "pasted").await.unwrap();
        sqlx::query("UPDATE clipboard_items SET last_used_at = datetime('now', '-40 days') WHERE id = 'pasted-long-ago'")
            .execute(&pool)
            .await
            .unwrap();

        // Pasting leaves the list order alone
        let first = &get_items(&pool, None, 10, 0).await.unwrap()[0];
        assert_eq!(first.id, "copied");

        let mut paths = get_retention_overflow_owned_paths(&pool, "days", 30, 0)
            .await
            .unwrap();
        paths.sort();
        assert_eq!(paths, ["pasted-long-ago", "unused"]);
        let deleted = cleanup_by_retention(&pool, "days", 30, 0).await.unwrap();
        assert_eq!(deleted, 2);
        let mut left: Vec<String> = get_items(&pool, None, 10, 0)
            .await
            .unwrap()
            .into_iter()
            .map(|item| item.id)
            .collect();
        left.sort();
        assert_eq!(left, ["copied", "pasted"]);
    }

    #[tokio::test]
    async fn test_search_empty_query() {
        let pool = test_pool().await;

        // Insert an item so the DB is not empty
        let item = NewClipboardItem {
            content_type: ContentType::PlainText,
            plain_text: "Some content".into(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "".into(),
            source_app_name: "".into(),
            content_size: 12,
            content_hash: "empty-q-hash".into(),
            extras: Default::default(),
        };
        insert_item(&pool, &item).await.unwrap();

        // Empty string query should return empty results (search_items_like returns vec![] for empty tokens)
        let results = search_items(&pool, "", None, 10, false).await.unwrap();
        assert!(results.is_empty());

        // Whitespace-only query should also return empty results
        let results = search_items(&pool, "   ", None, 10, false).await.unwrap();
        assert!(results.is_empty());
    }

    #[tokio::test]
    async fn test_search_special_chars() {
        let pool = test_pool().await;

        let item = NewClipboardItem {
            content_type: ContentType::PlainText,
            plain_text: "Normal text content".into(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "".into(),
            source_app_name: "".into(),
            content_size: 19,
            content_hash: "special-hash".into(),
            extras: Default::default(),
        };
        insert_item(&pool, &item).await.unwrap();

        // Search-special characters should not cause a crash
        // Quotes are treated as ordinary search characters
        let results = search_items(&pool, "\"quoted\"", None, 10, false).await;
        assert!(results.is_ok());

        // Asterisks should not crash
        let results = search_items(&pool, "text*", None, 10, false).await;
        assert!(results.is_ok());

        // Parentheses and boolean operators
        let results = search_items(&pool, "OR AND NOT", None, 10, false).await;
        assert!(results.is_ok());

        // Braces and brackets
        let results = search_items(&pool, "{test}[0]", None, 10, false).await;
        assert!(results.is_ok());
    }

    #[tokio::test]
    async fn test_search_single_char() {
        let pool = test_pool().await;

        let item = NewClipboardItem {
            content_type: ContentType::PlainText,
            plain_text: "X marks the spot".into(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "".into(),
            source_app_name: "".into(),
            content_size: 16,
            content_hash: "single-char-hash".into(),
            extras: Default::default(),
        };
        insert_item(&pool, &item).await.unwrap();

        // Single character search
        let results = search_items(&pool, "X", None, 10, false).await.unwrap();
        assert_eq!(results.len(), 1);
        assert!(results[0].plain_text.contains("X"));

        // Two character search
        let results = search_items(&pool, "ma", None, 10, false).await.unwrap();
        assert_eq!(results.len(), 1);
        assert!(results[0].plain_text.contains("marks"));

        // Single char with no match
        let results = search_items(&pool, "Z", None, 10, false).await.unwrap();
        assert!(results.is_empty());
    }

    #[tokio::test]
    async fn test_search_fuzzy_non_contiguous_characters() {
        let pool = test_pool().await;

        let item = NewClipboardItem {
            content_type: ContentType::PlainText,
            plain_text: "Hello World example".into(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "".into(),
            source_app_name: "".into(),
            content_size: 19,
            content_hash: "fuzzy-search-hash".into(),
            extras: Default::default(),
        };
        insert_item(&pool, &item).await.unwrap();

        let results = search_items(&pool, "hw", None, 10, false).await.unwrap();

        assert_eq!(results.len(), 1);
        assert!(results[0].plain_text.contains("Hello World"));

        let results = search_items(&pool, "hlo", None, 10, false).await.unwrap();

        assert_eq!(results.len(), 1);
        assert!(results[0].plain_text.contains("Hello World"));
    }

    #[tokio::test]
    async fn test_search_ranks_exact_then_ordered_then_unordered_matches() {
        let pool = test_pool().await;

        for (i, text) in [
            "List unrelated req",
            "req world List",
            "req List",
            "req hello List",
        ]
        .iter()
        .enumerate()
        {
            let item = NewClipboardItem {
                content_type: ContentType::PlainText,
                plain_text: text.to_string(),
                rich_content: None,
                thumbnail: None,
                image_path: None,
                file_path: None,
                file_name: None,
                source_app: "".into(),
                source_app_name: "".into(),
                content_size: text.len() as i64,
                content_hash: format!("ranked-fuzzy-search-hash-{}", i),
                extras: Default::default(),
            };
            insert_item(&pool, &item).await.unwrap();
        }

        let results = search_items(&pool, "req List", None, 10, false)
            .await
            .unwrap();
        let texts: Vec<&str> = results
            .iter()
            .map(|item| item.plain_text.as_str())
            .collect();

        assert_eq!(texts.first(), Some(&"req List"));
        assert_eq!(texts.last(), Some(&"List unrelated req"));
        assert!(texts[1..3].contains(&"req hello List"));
        assert!(texts[1..3].contains(&"req world List"));
    }

    #[tokio::test]
    async fn test_get_item_detail_with_rich_content() {
        let pool = test_pool().await;

        let rich_html = "<p>Hello <strong>World</strong></p>";
        let item = NewClipboardItem {
            content_type: ContentType::RichText,
            plain_text: "Hello World".into(),
            rich_content: Some(rich_html.as_bytes().to_vec()),
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "com.test.editor".into(),
            source_app_name: "TestEditor".into(),
            content_size: rich_html.len() as i64,
            content_hash: "rich-hash".into(),
            extras: Default::default(),
        };

        let id = insert_item(&pool, &item).await.unwrap();

        let detail = get_item_detail(&pool, &id).await.unwrap();
        assert!(detail.is_some());

        let (ct, pt, rc, _ip, _fp, _fn, cs, _) = detail.unwrap();
        assert_eq!(ct, "rich_text");
        assert_eq!(pt, "Hello World");
        assert_eq!(rc, Some(rich_html.to_string()));
        assert_eq!(cs, rich_html.len() as i64);

        // Test with UTF-8 rich content containing CJK characters
        let cjk_html = "<p>你好世界 こんにちは 🌍</p>";
        let cjk_item = NewClipboardItem {
            content_type: ContentType::RichText,
            plain_text: "你好世界".into(),
            rich_content: Some(cjk_html.as_bytes().to_vec()),
            thumbnail: None,
            image_path: None,
            file_path: None,
            file_name: None,
            source_app: "".into(),
            source_app_name: "".into(),
            content_size: cjk_html.len() as i64,
            content_hash: "cjk-rich-hash".into(),
            extras: Default::default(),
        };

        let cjk_id = insert_item(&pool, &cjk_item).await.unwrap();
        let cjk_detail = get_item_detail(&pool, &cjk_id).await.unwrap();
        assert!(cjk_detail.is_some());

        let (_, _, cjk_rc, _, _, _, _, _) = cjk_detail.unwrap();
        assert_eq!(cjk_rc, Some(cjk_html.to_string()));
    }
    #[tokio::test]
    async fn note_names_are_searchable_and_exact_names_rank_first() {
        let pool = test_pool().await;
        for (id, body, favorite) in [
            ("note", "82719406", true),
            ("body", "公司 VPN 账号", true),
            ("other", "unrelated", false),
        ] {
            sqlx::query("INSERT INTO clipboard_items (id, content_type, plain_text, content_hash, is_favorited) VALUES (?, 'plain_text', ?, ?, ?)")
                .bind(id).bind(body).bind(id).bind(favorite).execute(&pool).await.unwrap();
        }
        sqlx::query("UPDATE clipboard_items SET note_title = '公司 VPN 账号', updated_at = '2000-01-01' WHERE id IN ('note', 'other')").execute(&pool).await.unwrap();
        let found = search_items(&pool, "公司 VPN 账号", None, 10, true)
            .await
            .unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].id, "note");
        assert_eq!(found[0].plain_text, "82719406");
        assert_eq!(
            search_items(&pool, "VPN", None, 10, false)
                .await
                .unwrap()
                .len(),
            3
        );
        assert!(
            search_items(&pool, "VPN", Some("image"), 10, true)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn note_metadata_survives_dedup_and_unfavorite_without_changing_content_or_recency() {
        let pool = test_pool().await;
        sqlx::query("INSERT INTO clipboard_items (id, content_type, plain_text, rich_content, thumbnail, content_hash, is_favorited, updated_at) VALUES ('note-life', 'rich_text', '82719406', X'4142', X'0102', 'note-hash', 1, '2000-01-01')").execute(&pool).await.unwrap();
        assert!(
            update_note_title(&pool, "note-life", "Company VPN")
                .await
                .unwrap()
        );
        let row: (String, Vec<u8>, Vec<u8>, String, bool, String) = sqlx::query_as("SELECT plain_text, rich_content, thumbnail, content_hash, is_favorited, updated_at FROM clipboard_items WHERE id = 'note-life'").fetch_one(&pool).await.unwrap();
        assert_eq!(
            row,
            (
                "82719406".into(),
                vec![65, 66],
                vec![1, 2],
                "note-hash".into(),
                true,
                "2000-01-01".into()
            )
        );
        assert_eq!(
            get_items(&pool, None, 10, 0).await.unwrap()[0].note_title,
            "Company VPN"
        );
        assert_eq!(
            get_favorited_items(&pool, None, 10, 0).await.unwrap()[0].note_title,
            "Company VPN"
        );
        assert_eq!(
            get_item_detail(&pool, "note-life")
                .await
                .unwrap()
                .unwrap()
                .7,
            "Company VPN"
        );
        assert_eq!(
            get_item_by_id(&pool, "note-life").await.unwrap().unwrap().1,
            "82719406"
        );
        assert_eq!(
            find_and_bump_by_hash(&pool, "note-hash").await.unwrap(),
            Some("note-life".into())
        );
        sqlx::query("UPDATE clipboard_items SET is_favorited = 0 WHERE id = 'note-life'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            search_items(&pool, "Company VPN", None, 10, false)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            search_items(&pool, "Company VPN", None, 10, true)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(update_note_title(&pool, "note-life", "").await.unwrap());
        assert!(
            search_items(&pool, "Company VPN", None, 10, false)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            get_item_by_id(&pool, "note-life").await.unwrap().unwrap().1,
            "82719406"
        );
        assert!(!update_note_title(&pool, "missing", "title").await.unwrap());
        delete_item(&pool, "note-life").await.unwrap();
        assert!(get_items(&pool, None, 10, 0).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn note_search_escapes_wildcards_and_allows_duplicate_names_across_types() {
        let pool = test_pool().await;
        for (id, ct) in [("n1", "image"), ("n2", "file")] {
            sqlx::query(
                "INSERT INTO clipboard_items (id, content_type, content_hash) VALUES (?, ?, ?)",
            )
            .bind(id)
            .bind(ct)
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
            update_note_title(&pool, id, "VPN 100%_home").await.unwrap();
        }
        assert_eq!(
            search_items(&pool, "100%_home", None, 10, false)
                .await
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            search_items(&pool, "vpn", Some("image"), 10, false)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            search_items(&pool, "100%_work", None, 10, false)
                .await
                .unwrap()
                .is_empty()
        );
    }
}

#[cfg(test)]
mod fts_retirement;
pub mod models;
#[cfg(test)]
mod performance;
pub mod queries;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::collections::HashMap;
use std::fs;
use std::str::FromStr;
use std::sync::RwLock;
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// Migrations are additive, so a database already migrated by a newer build
/// (a dev build, or a downgrade) stays readable. Without `ignore_missing`, an
/// older release refuses to start on it.
static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate::Migrator {
    ignore_missing: true,
    ..sqlx::migrate!("./migrations")
};

/// Get the database file path based on the app data directory.
fn db_path(app: &AppHandle) -> String {
    let app_data = app
        .path()
        .app_data_dir()
        .expect("Failed to get app data dir");
    fs::create_dir_all(&app_data).expect("Failed to create app data dir");
    app_data.join("recopy.db").to_string_lossy().to_string()
}

/// Initialize the database connection pool and run migrations.
pub async fn init(app: &AppHandle) -> Result<SqlitePool, sqlx::Error> {
    let db_url = format!("sqlite://{}?mode=rwc", db_path(app));

    let options = SqliteConnectOptions::from_str(&db_url)?
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        // Safe with WAL: a power cut can lose the last commits, never corrupt the file.
        .synchronous(sqlx::sqlite::SqliteSynchronous::Normal)
        // A capture must outwait compact_if_fragmented() instead of failing.
        .busy_timeout(Duration::from_secs(30))
        .create_if_missing(true);

    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        // The defaults close every idle connection after 10 minutes, so the first
        // panel open after a break paid for reopening the database.
        .idle_timeout(None)
        .max_lifetime(None)
        .connect_with(options)
        .await?;

    // Run migrations
    MIGRATOR.run(&pool).await?;

    let settings = queries::get_all_settings(&pool)
        .await?
        .into_iter()
        .collect::<HashMap<_, _>>();

    // Store pool in app state
    app.manage(SettingsCache::new(settings));
    app.manage(DbPool(pool.clone()));

    log::info!("Database initialized at: {}", db_url);

    Ok(pool)
}

/// Wrapper around SqlitePool for Tauri state management.
pub struct DbPool(pub SqlitePool);

/// In-memory settings snapshot for synchronous UI hot paths.
pub struct SettingsCache(RwLock<HashMap<String, String>>);

impl SettingsCache {
    pub fn new(settings: HashMap<String, String>) -> Self {
        Self(RwLock::new(settings))
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.0.read().ok()?.get(key).cloned()
    }

    pub fn set(&self, key: String, value: String) {
        if let Ok(mut settings) = self.0.write() {
            settings.insert(key, value);
        }
    }
}

/// Helper to create a test pool with in-memory SQLite and run migrations.
#[cfg(test)]
pub(crate) async fn test_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .unwrap()
        .create_if_missing(true);

    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();

    MIGRATOR.run(&pool).await.unwrap();
    pool
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn note_migration_preserves_legacy_data_and_applies_once() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        let legacy = sqlx::migrate::Migrator {
            migrations: std::borrow::Cow::Owned(
                MIGRATOR
                    .migrations
                    .iter()
                    .filter(|m| m.version < 5)
                    .cloned()
                    .collect(),
            ),
            ..sqlx::migrate::Migrator::DEFAULT
        };
        legacy.run(&pool).await.unwrap();
        sqlx::query("INSERT INTO clipboard_items (id, content_type, plain_text, rich_content, thumbnail, content_hash, is_favorited, created_at, updated_at) VALUES ('legacy', 'plain_text', '82719406', X'4142', X'0102', 'hash', 1, '2000-01-01', '2000-01-02')").execute(&pool).await.unwrap();
        MIGRATOR.run(&pool).await.unwrap();
        MIGRATOR.run(&pool).await.unwrap();
        let row: (String, Vec<u8>, Vec<u8>, String, bool, String, String, String) = sqlx::query_as("SELECT plain_text, rich_content, thumbnail, content_hash, is_favorited, created_at, updated_at, note_title FROM clipboard_items WHERE id = 'legacy'").fetch_one(&pool).await.unwrap();
        assert_eq!(
            row,
            (
                "82719406".into(),
                vec![65, 66],
                vec![1, 2],
                "hash".into(),
                true,
                "2000-01-01".into(),
                "2000-01-02".into(),
                String::new()
            )
        );
    }

    async fn insert_inline_thumbnail(pool: &SqlitePool, id: &str, bytes: usize) {
        sqlx::query(
            "INSERT INTO clipboard_items (id, content_type, content_hash, thumbnail)
             VALUES (?, 'image', ?, zeroblob(?))",
        )
        .bind(id)
        .bind(id)
        .bind(bytes as i64)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn count(pool: &SqlitePool, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
    }

    #[tokio::test]
    async fn inline_thumbnails_move_out_of_the_item_table_and_stay_readable() {
        let pool = test_pool().await;
        for i in 0..250 {
            insert_inline_thumbnail(&pool, &format!("old-{i}"), 10 + i).await;
        }
        // Readable before the move, as after an upgrade that has not reached the row yet.
        let before = queries::get_thumbnail(&pool, "old-7").await.unwrap();
        assert_eq!(before.map(|t| t.len()), Some(17));

        assert_eq!(queries::move_inline_thumbnails(&pool).await.unwrap(), 250);
        assert_eq!(queries::move_inline_thumbnails(&pool).await.unwrap(), 0);

        let inline = "SELECT count(*) FROM clipboard_items WHERE thumbnail IS NOT NULL";
        assert_eq!(count(&pool, inline).await, 0);
        for i in 0..250 {
            let id = format!("old-{i}");
            let thumbnail = queries::get_thumbnail(&pool, &id).await.unwrap();
            assert_eq!(thumbnail.map(|t| t.len()), Some(10 + i), "{id}");
        }
    }

    #[tokio::test]
    async fn moving_thumbnails_keeps_a_newer_one_and_ignores_deleted_items() {
        let pool = test_pool().await;
        insert_inline_thumbnail(&pool, "both", 5).await;
        queries::update_thumbnail(&pool, "both", b"newer")
            .await
            .unwrap();
        queries::move_inline_thumbnails(&pool).await.unwrap();
        let kept = queries::get_thumbnail(&pool, "both").await.unwrap();
        assert_eq!(kept.as_deref(), Some(b"newer".as_slice()));

        // An async file thumbnail can finish after its item was deleted.
        queries::update_thumbnail(&pool, "gone", b"late")
            .await
            .unwrap();
        assert_eq!(queries::get_thumbnail(&pool, "gone").await.unwrap(), None);
    }

    #[tokio::test]
    async fn every_delete_path_removes_the_thumbnail() {
        let pool = test_pool().await;
        let rows = "SELECT count(*) FROM item_thumbnails";
        for path in ["delete", "clear", "days", "count"] {
            insert_inline_thumbnail(&pool, "a", 5).await;
            insert_inline_thumbnail(&pool, "b", 5).await;
            queries::move_inline_thumbnails(&pool).await.unwrap();
            assert_eq!(count(&pool, rows).await, 2);
            sqlx::query("UPDATE clipboard_items SET created_at = '2000-01-01'")
                .execute(&pool)
                .await
                .unwrap();
            let left = match path {
                "delete" => queries::delete_item(&pool, "a").await.map(|_| 1),
                "clear" => queries::clear_history(&pool).await.map(|_| 0),
                "days" => queries::cleanup_by_retention(&pool, "days", 30, 0)
                    .await
                    .map(|_| 0),
                _ => queries::cleanup_by_retention(&pool, "count", 0, 1)
                    .await
                    .map(|_| 1),
            }
            .unwrap();
            assert_eq!(count(&pool, rows).await, left, "{path}");
            queries::clear_history(&pool).await.unwrap();
        }
    }

    #[tokio::test]
    async fn compaction_runs_only_on_a_fragmented_file_and_keeps_every_row() {
        let pool = test_pool().await;
        for i in 0..40 {
            insert_inline_thumbnail(&pool, &format!("item-{i:02}"), 1024 * 1024).await;
        }
        assert_eq!(queries::compact_if_fragmented(&pool).await.unwrap(), None);

        sqlx::query("DELETE FROM clipboard_items WHERE id >= 'item-04'")
            .execute(&pool)
            .await
            .unwrap();
        let released = queries::compact_if_fragmented(&pool).await.unwrap();
        assert!(released.is_some_and(|bytes| bytes > 32 * 1024 * 1024));

        let free = "SELECT freelist_count FROM pragma_freelist_count";
        assert_eq!(count(&pool, free).await, 0);
        let bytes = "SELECT sum(length(thumbnail)) FROM clipboard_items";
        assert_eq!(count(&pool, bytes).await, 4 * 1024 * 1024);
        assert_eq!(queries::compact_if_fragmented(&pool).await.unwrap(), None);
    }

    #[tokio::test]
    async fn compaction_after_moving_thumbnails_survives_an_interruption() {
        let pool = test_pool().await;
        for i in 0..200 {
            insert_inline_thumbnail(&pool, &format!("old-{i}"), 10).await;
        }
        queries::move_inline_thumbnails(&pool).await.unwrap();

        // The app quits before compacting; the next start finds nothing left to move.
        assert_eq!(queries::move_inline_thumbnails(&pool).await.unwrap(), 0);
        let compact = || queries::compact_if_fragmented(&pool);
        assert!(compact().await.unwrap().is_some());
        assert_eq!(compact().await.unwrap(), None);

        // A handful of leftovers is not worth a rebuild.
        insert_inline_thumbnail(&pool, "late", 10).await;
        queries::move_inline_thumbnails(&pool).await.unwrap();
        assert_eq!(compact().await.unwrap(), None);
    }

    #[tokio::test]
    async fn older_build_starts_on_a_database_migrated_by_a_newer_one() {
        let pool = test_pool().await;
        let latest = MIGRATOR.migrations.last().unwrap();
        let newer = sqlx::migrate::Migration::new(
            latest.version + 1,
            "from a newer build".into(),
            sqlx::migrate::MigrationType::Simple,
            sqlx::SqlStr::from_static("SELECT 1"),
            false,
        );
        let newer_build = sqlx::migrate::Migrator {
            migrations: std::borrow::Cow::Owned(
                MIGRATOR.migrations.iter().cloned().chain([newer]).collect(),
            ),
            ..sqlx::migrate::Migrator::DEFAULT
        };
        newer_build.run(&pool).await.unwrap();

        MIGRATOR.run(&pool).await.unwrap();
    }

    #[tokio::test]
    async fn test_tables_exist() {
        let pool = test_pool().await;

        let tables: Vec<(String,)> = sqlx::query_as(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_sqlx_%' ORDER BY name",
        )
        .fetch_all(&pool)
        .await
        .unwrap();

        let names: Vec<&str> = tables.iter().map(|t| t.0.as_str()).collect();
        assert!(names.contains(&"clipboard_items"));
        assert!(names.contains(&"groups"));
        assert!(names.contains(&"item_groups"));
        assert!(names.contains(&"settings"));
    }

    #[tokio::test]
    async fn test_clipboard_item_crud() {
        let pool = test_pool().await;

        // Insert
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO clipboard_items (id, content_type, plain_text, content_size, content_hash)
             VALUES (?, 'plain_text', 'Hello, World!', 13, 'abc123')",
        )
        .bind(&id)
        .execute(&pool)
        .await
        .unwrap();

        // Read
        let row: (String, String, String) =
            sqlx::query_as("SELECT id, content_type, plain_text FROM clipboard_items WHERE id = ?")
                .bind(&id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(row.0, id);
        assert_eq!(row.1, "plain_text");
        assert_eq!(row.2, "Hello, World!");

        // Update (favorite)
        sqlx::query("UPDATE clipboard_items SET is_favorited = 1 WHERE id = ?")
            .bind(&id)
            .execute(&pool)
            .await
            .unwrap();

        let fav: (bool,) = sqlx::query_as("SELECT is_favorited FROM clipboard_items WHERE id = ?")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(fav.0);

        // Delete
        sqlx::query("DELETE FROM clipboard_items WHERE id = ?")
            .bind(&id)
            .execute(&pool)
            .await
            .unwrap();

        let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM clipboard_items WHERE id = ?")
            .bind(&id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count.0, 0);
    }

    #[tokio::test]
    async fn test_legacy_fts5_search() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        fts_retirement::legacy_migrator().run(&pool).await.unwrap();

        // Insert test data into both clipboard_items and clipboard_fts
        let test_data = [
            ("id-1", "Hello World"),
            ("id-2", "支持中文搜索功能"),
            ("id-3", "Rust programming language"),
        ];

        for (id, text) in &test_data {
            sqlx::query(
                "INSERT INTO clipboard_items (id, content_type, plain_text, content_size, content_hash)
                 VALUES (?, 'plain_text', ?, ?, ?)",
            )
            .bind(id)
            .bind(text)
            .bind(text.len() as i64)
            .bind(format!("hash-{}", id))
            .execute(&pool)
            .await
            .unwrap();

            // Manually sync to FTS table
            sqlx::query(
                "INSERT INTO clipboard_fts (item_id, plain_text, file_name, source_app_name)
                 VALUES (?, ?, '', '')",
            )
            .bind(id)
            .bind(text)
            .execute(&pool)
            .await
            .unwrap();
        }

        // Search English substring (trigram requires >= 3 chars)
        let results: Vec<(String,)> = sqlx::query_as(
            "SELECT item_id FROM clipboard_fts WHERE clipboard_fts MATCH '\"World\"'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, "id-1");

        // Search Chinese substring (trigram: 3 unicode codepoints minimum)
        let results: Vec<(String,)> = sqlx::query_as(
            "SELECT item_id FROM clipboard_fts WHERE clipboard_fts MATCH '\"中文搜\"'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, "id-2");

        // Search "Rust" (4 chars, should work)
        let results: Vec<(String,)> = sqlx::query_as(
            "SELECT item_id FROM clipboard_fts WHERE clipboard_fts MATCH '\"Rust\"'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].0, "id-3");

        // No results
        let results: Vec<(String,)> = sqlx::query_as(
            "SELECT item_id FROM clipboard_fts WHERE clipboard_fts MATCH '\"xyz123\"'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(results.len(), 0);
    }

    #[tokio::test]
    async fn image_path_lookup_uses_covering_index() {
        let pool = test_pool().await;

        let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(
            "EXPLAIN QUERY PLAN SELECT image_path FROM clipboard_items WHERE image_path IS NOT NULL",
        )
        .fetch_all(&pool)
        .await
        .unwrap();

        let index = "COVERING INDEX idx_clipboard_items_image_path";
        assert!(
            plan.iter().any(|row| row.3.contains(index)),
            "unexpected plan: {plan:?}"
        );
    }

    async fn query_plan<'q>(
        pool: &SqlitePool,
        query: sqlx::query::QueryAs<
            'q,
            sqlx::Sqlite,
            (i64, i64, i64, String),
            sqlx::sqlite::SqliteArguments,
        >,
    ) -> Vec<String> {
        let rows = query.fetch_all(pool).await.unwrap();
        rows.into_iter().map(|row| row.3).collect()
    }

    // The planner has no sqlite_stat1 on user databases, so these guard the
    // stats-free plan that real installs get.
    #[tokio::test]
    async fn retention_image_path_lookup_uses_covering_index() {
        let pool = test_pool().await;

        let plan = query_plan(
            &pool,
            sqlx::query_as(
                "EXPLAIN QUERY PLAN SELECT image_path FROM clipboard_items
                 WHERE is_favorited = 0
                   AND created_at < datetime('now', ? || ' days')
                   AND image_path IS NOT NULL",
            )
            .bind("-60"),
        )
        .await;

        let index = "COVERING INDEX idx_clipboard_items_favorited_created_at (is_favorited=? AND created_at<?)";
        assert!(
            plan.iter().any(|detail| detail.contains(index)),
            "unexpected plan: {plan:?}"
        );
    }

    #[tokio::test]
    async fn retention_delete_searches_expired_rows_only() {
        let pool = test_pool().await;

        let plan = query_plan(
            &pool,
            sqlx::query_as(
                "EXPLAIN QUERY PLAN DELETE FROM clipboard_items
                 WHERE is_favorited = 0 AND created_at < datetime('now', ? || ' days')",
            )
            .bind("-60"),
        )
        .await;

        let index = "idx_clipboard_items_favorited_created_at (is_favorited=? AND created_at<?)";
        assert!(
            plan.iter().any(|detail| detail.contains(index)),
            "unexpected plan: {plan:?}"
        );
    }

    #[tokio::test]
    async fn retention_count_image_path_lookup_reads_overflow_rows_only() {
        let pool = test_pool().await;

        let sql = format!(
            "EXPLAIN QUERY PLAN {}",
            queries::RETENTION_COUNT_IMAGE_PATHS_SQL
        );
        let plan = query_plan(&pool, sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(1000)).await;

        let outer = "SEARCH clipboard_items USING INDEX sqlite_autoindex_clipboard_items_1 (id=?)";
        let overflow =
            "COVERING INDEX idx_clipboard_items_favorited_updated_at_id (is_favorited=?)";
        assert!(
            plan.iter().any(|detail| detail.contains(outer)),
            "unexpected plan: {plan:?}"
        );
        assert!(
            plan.iter().any(|detail| detail.contains(overflow)),
            "unexpected plan: {plan:?}"
        );
    }

    #[tokio::test]
    async fn legacy_dedup_lookup_uses_hash_index_without_sort() {
        let pool = test_pool().await;

        let plan = query_plan(
            &pool,
            sqlx::query_as(
                "EXPLAIN QUERY PLAN UPDATE clipboard_items SET updated_at = datetime('now')
                 WHERE id = (SELECT id FROM clipboard_items WHERE content_hash = ?
                   AND content_type = ? AND rich_content IS ?
                   AND (content_type != 'image' OR image_path IS NOT NULL)
                   ORDER BY updated_at DESC, id DESC LIMIT 1) RETURNING id",
            )
            .bind("hash")
            .bind("image")
            .bind(None::<Vec<u8>>),
        )
        .await;

        let index =
            "idx_clipboard_items_hash_type_updated_at_id (content_hash=? AND content_type=?)";
        assert!(
            plan.iter().any(|detail| detail.contains(index)),
            "unexpected plan: {plan:?}"
        );
        assert!(
            !plan.iter().any(|detail| detail.contains("TEMP B-TREE")),
            "legacy lookup sorts: {plan:?}"
        );
    }

    #[tokio::test]
    async fn test_default_settings() {
        let pool = test_pool().await;

        let shortcut: (String,) =
            sqlx::query_as("SELECT value FROM settings WHERE key = 'shortcut'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(shortcut.0, "CommandOrControl+Shift+V");

        let theme: (String,) = sqlx::query_as("SELECT value FROM settings WHERE key = 'theme'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(theme.0, "system");

        let max_size: (String,) =
            sqlx::query_as("SELECT value FROM settings WHERE key = 'max_item_size_mb'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(max_size.0, "10");
    }
}

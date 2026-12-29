//! Commands for the files behind an item. Everything here may touch a slow or missing
//! disk, so it runs on blocking workers and gives up instead of keeping the panel waiting.

use crate::clipboard::file_kind::{FileKind, classify, is_special};
use crate::clipboard::files::{
    self, CapturedFiles, FileCapture, ResolvedFile, SOURCE_MISSING, resolve, same_content,
    same_snapshot,
};
use crate::clipboard::preview::{self, FilePreview, PreviewMode, stored_kind};
use crate::clipboard::resources;
use crate::db::{
    DbPool,
    queries::{self, FileLocation},
};
use serde::Serialize;
use sqlx::SqlitePool;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tauri::{AppHandle, State};
use tokio::sync::Semaphore;

const DISK_TIMEOUT: Duration = Duration::from_secs(2);
/// The user asked for the file, so a sleeping disk gets the time to spin up.
const ACTION_TIMEOUT: Duration = Duration::from_secs(15);
/// The clipboard is not read again before this ends, and may have changed twice by then.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);
/// Long enough for the system to open its first Office document.
const PICTURE_TIMEOUT: Duration = Duration::from_secs(3);
const PREVIEW_PICTURE_EDGE: u32 = 1600;

/// Apart from the capture slots: a file on a sleeping volume must not delay saving a
/// screenshot.
static PICTURE_SLOTS: Semaphore = Semaphore::const_new(2);
/// Status checks and lookups for pictures are counted apart, since a check on a dead volume
/// keeps its slot until the system gives up.
static STATUS_SLOTS: Semaphore = Semaphore::const_new(8);
static LOOKUP_SLOTS: Semaphore = Semaphore::const_new(8);
static PREVIEW_SLOTS: Semaphore = Semaphore::const_new(4);
static ACTION_SLOTS: Semaphore = Semaphore::const_new(4);
static CAPTURE_SLOTS: Semaphore = Semaphore::const_new(4);

/// Items whose files could not be drawn. Asking again on every scroll would be wasted
/// work; a restart, opening the preview or copying the file again gives them another chance.
static WITHOUT_THUMBNAIL: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

pub fn retry_thumbnail(id: &str) {
    WITHOUT_THUMBNAIL.lock().unwrap().remove(id);
}

/// A quick look at the disk. None if the volume does not answer in time.
async fn on_disk<T: Send + 'static>(
    slots: &'static Semaphore,
    look: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    on_disk_within(DISK_TIMEOUT, slots, look).await
}

async fn on_disk_within<T: Send + 'static>(
    limit: Duration,
    slots: &'static Semaphore,
    look: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let run = async {
        let permit = slots.acquire().await.ok()?;
        let look = move || {
            let _permit = permit;
            look()
        };
        tokio::task::spawn_blocking(look).await.ok()
    };
    tokio::time::timeout(limit, run).await.ok().flatten()
}

/// Look at the files of an item because the user wants to use them.
pub async fn for_action<T: Send + 'static>(
    look: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    on_disk_within(ACTION_TIMEOUT, &ACTION_SLOTS, look)
        .await
        .ok_or_else(|| "The volume does not answer".into())
}

/// Decide what to keep of copied files, without letting a dead volume hold up later copies.
pub async fn capture_files(
    paths: Vec<String>,
    app_data: PathBuf,
    max_bytes: u64,
) -> Option<FileCapture> {
    let copied = paths.clone();
    capture_within(CAPTURE_TIMEOUT, paths, move || {
        crate::platform::with_autorelease_pool(|| files::capture(copied, &app_data, max_bytes))
    })
    .await
}

/// A copy that is finished too late belongs to nobody; the cleanup at the next start
/// removes it.
async fn capture_within(
    limit: Duration,
    paths: Vec<String>,
    capture: impl FnOnce() -> Option<FileCapture> + Send + 'static,
) -> Option<FileCapture> {
    match on_disk_within(limit, &CAPTURE_SLOTS, capture).await {
        Some(captured) => captured,
        None => {
            log::warn!("Copied files do not answer; keeping their paths only");
            Some(FileCapture::Files(CapturedFiles::unchecked(paths)))
        }
    }
}

async fn location(pool: &SqlitePool, id: &str) -> Result<FileLocation, String> {
    queries::get_file_location(pool, id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Item not found".to_string())
}

/// The thumbnail of an item, drawn now if it has none yet. None if it cannot have one.
pub async fn ensure_thumbnail(pool: &SqlitePool, id: &str) -> Result<Option<Vec<u8>>, String> {
    let stored = queries::get_thumbnail(pool, id)
        .await
        .map_err(|e| e.to_string())?;
    if stored.is_some() {
        return Ok(stored);
    }
    if WITHOUT_THUMBNAIL.lock().unwrap().contains(id) {
        return Ok(None);
    }
    draw_thumbnail(pool, id, false).await
}

/// Draw an item's thumbnail again, since its file may have been edited in place. A file
/// that cannot be drawn now keeps the old one. Returns whether the picture changed.
pub async fn redraw_thumbnail(pool: &SqlitePool, id: &str) -> Result<bool, String> {
    let before = queries::get_thumbnail(pool, id)
        .await
        .map_err(|e| e.to_string())?;
    let drawn = draw_thumbnail(pool, id, true).await?;
    Ok(drawn.is_some() && drawn != before)
}

async fn draw_thumbnail(
    pool: &SqlitePool,
    id: &str,
    replace: bool,
) -> Result<Option<Vec<u8>>, String> {
    let location = location(pool, id).await?;
    let drawable = match location.content_type.as_str() {
        "image" => true,
        "file" => stored_kind(&location).has_thumbnail(),
        _ => false,
    };
    if !drawable {
        return Ok(None);
    }
    // Before taking a slot, so that a dead volume cannot keep all other pictures waiting.
    let Some(source) = find_picture_source(location).await else {
        return Ok(None);
    };
    let permit = PICTURE_SLOTS.acquire().await.map_err(|e| e.to_string())?;
    // The capture or another card may have drawn it while this one was waiting.
    if !replace
        && let Some(bytes) = queries::get_thumbnail(pool, id)
            .await
            .map_err(|e| e.to_string())?
    {
        return Ok(Some(bytes));
    }
    let drawn = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let (path, kind) = source?;
        resources::file_thumbnail(&path, kind)
    })
    .await
    .map_err(|e| e.to_string())
    .flatten();
    match drawn {
        Ok(bytes) => {
            queries::update_thumbnail(pool, id, &bytes)
                .await
                .map_err(|e| e.to_string())?;
            Ok(Some(bytes))
        }
        Err(error) => {
            log::debug!("No thumbnail for {}: {}", id, error);
            WITHOUT_THUMBNAIL.lock().unwrap().insert(id.to_string());
            Ok(None)
        }
    }
}

/// The file that stands for an item: its original image, or the first file still there.
fn picture_source(location: &FileLocation) -> Result<(PathBuf, FileKind), String> {
    if let Some(path) = &location.image_path {
        return Ok((path.into(), FileKind::Image));
    }
    let path = resolve(location)
        .into_iter()
        .find_map(|file| file.available)
        .ok_or(SOURCE_MISSING)?;
    if is_special(&path) {
        return Err("Not a file with content".into());
    }
    let kind = match stored_kind(location) {
        FileKind::Multiple => classify(&path),
        kind => kind,
    };
    Ok((path, kind))
}

/// None if the volume does not answer. Stored images are ours and need no check.
async fn find_picture_source(
    location: FileLocation,
) -> Option<Result<(PathBuf, FileKind), String>> {
    if location.image_path.is_some() {
        return Some(picture_source(&location));
    }
    on_disk(&LOOKUP_SLOTS, move || picture_source(&location)).await
}

/// Get the thumbnail for a single clipboard item (lazy loading).
/// Raw binary response (ArrayBuffer in JS); `Vec<u8>` would serialize as a JSON
/// number array several times the PNG size. Empty body = no thumbnail.
#[tauri::command]
pub async fn get_thumbnail(
    db: State<'_, DbPool>,
    id: String,
) -> Result<tauri::ipc::Response, String> {
    let bytes = ensure_thumbnail(&db.0, &id).await?;
    Ok(tauri::ipc::Response::new(bytes.unwrap_or_default()))
}

/// A large picture of the item's file for the preview window, drawn by the system.
/// Empty body = the system cannot draw it either.
#[tauri::command]
pub async fn get_preview_picture(
    db: State<'_, DbPool>,
    id: String,
) -> Result<tauri::ipc::Response, String> {
    let location = location(&db.0, &id).await?;
    let source = find_picture_source(location)
        .await
        .unwrap_or_else(|| Err("The volume does not answer".into()));
    let permit = PICTURE_SLOTS.acquire().await.map_err(|e| e.to_string())?;
    let drawn = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let (path, kind) = source?;
        resources::system_picture(&path, PREVIEW_PICTURE_EDGE, kind)
    })
    .await
    .map_err(|e| e.to_string())
    .flatten();
    let bytes = match drawn {
        Ok(bytes) => Some(bytes),
        Err(_) => ensure_thumbnail(&db.0, &id).await?,
    };
    Ok(tauri::ipc::Response::new(bytes.unwrap_or_default()))
}

/// What to show for a file item, including a size to lay the window out with.
pub async fn build_preview(pool: &SqlitePool, id: &str) -> Result<FilePreview, String> {
    let location = location(pool, id).await?;
    let fallback = FilePreview::unavailable(&location);
    let Some(mut preview) = on_disk(&PREVIEW_SLOTS, move || preview::build(&location)).await else {
        return Ok(fallback);
    };

    let wants_shape = matches!(
        preview.mode,
        PreviewMode::Page | PreviewMode::Video | PreviewMode::Pdf | PreviewMode::Image
    );
    if wants_shape && preview.dimensions.is_none() {
        retry_thumbnail(id);
        let (pool, id) = (pool.clone(), id.to_string());
        // A task of its own: a slow thumbnail still gets stored after we stop waiting.
        let task = tokio::spawn(async move { ensure_thumbnail(&pool, &id).await });
        let thumbnail = match tokio::time::timeout(PICTURE_TIMEOUT, task).await {
            Ok(Ok(Ok(thumbnail))) => thumbnail,
            _ => None,
        };
        preview.dimensions = thumbnail
            .as_deref()
            .and_then(preview::dimensions_from_thumbnail);
        if preview.mode == PreviewMode::Page && thumbnail.is_none() {
            preview.mode = PreviewMode::Info;
        }
    }
    Ok(preview)
}

/// Kept copies can be opened, and so edited. An item whose copy no longer is what was copied
/// stays as it is, but stops standing for that content: the fresh copy gets its own item.
pub async fn release_edited_copies(
    pool: &SqlitePool,
    hash: &str,
    fresh: &Path,
) -> Result<(), String> {
    let kept = queries::get_snapshots_by_hash(pool, hash)
        .await
        .map_err(|e| e.to_string())?;
    for (id, dir) in kept {
        let fresh = fresh.to_path_buf();
        let intact = tokio::task::spawn_blocking(move || {
            same_snapshot(&fresh, dir.as_ref()).unwrap_or(false)
        })
        .await
        .map_err(|e| e.to_string())?;
        if !intact {
            queries::release_hash(pool, &id)
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[derive(Serialize)]
pub struct FileStatus {
    pub total: usize,
    pub missing: usize,
    pub has_thumbnail: bool,
}

/// How many of an item's files are still there. A volume that does not answer counts as
/// present: claiming that a file is lost has to be certain.
#[tauri::command]
pub async fn get_file_status(db: State<'_, DbPool>, id: String) -> Result<FileStatus, String> {
    let location = location(&db.0, &id).await?;
    let has_thumbnail = queries::has_thumbnail(&db.0, &id)
        .await
        .map_err(|e| e.to_string())?;
    let (total, missing) = on_disk(&STATUS_SLOTS, move || {
        let files = resolve(&location);
        let missing = files.iter().filter(|f| f.available.is_none()).count();
        (files.len(), missing)
    })
    .await
    .unwrap_or((0, 0));
    Ok(FileStatus {
        total,
        missing,
        has_thumbnail,
    })
}

/// Run a file manager action on the item's first available file, then hide the panel.
async fn with_file(
    app: &AppHandle,
    db: &DbPool,
    id: &str,
    action: fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let location = location(&db.0, id).await?;
    let path = for_action(move || {
        let file = resolve(&location)
            .into_iter()
            .find(|file| file.available.is_some())?;
        Some(user_facing_path(&file))
    })
    .await?
    .ok_or(SOURCE_MISSING)?;
    // Apart from the lookup: a file must not open long after the user was told it cannot.
    tokio::task::spawn_blocking(move || action(&path))
        .await
        .map_err(|e| e.to_string())??;
    crate::hide_main_window(app);
    Ok(())
}

/// The user's own file, so that edits do not land in our copy; unless it is gone or was
/// overwritten, as names in temp directories often are.
fn user_facing_path(file: &ResolvedFile) -> PathBuf {
    let original = PathBuf::from(&file.original);
    match &file.available {
        Some(copy) if *copy != original && !same_content(copy, &original).unwrap_or(false) => {
            copy.clone()
        }
        _ => original,
    }
}

#[tauri::command]
pub async fn open_file_item(
    app: AppHandle,
    db: State<'_, DbPool>,
    id: String,
) -> Result<(), String> {
    with_file(&app, &db, &id, crate::platform::files::open).await
}

#[tauri::command]
pub async fn reveal_file_item(
    app: AppHandle,
    db: State<'_, DbPool>,
    id: String,
) -> Result<(), String> {
    with_file(&app, &db, &id, crate::platform::files::reveal).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::{ContentType, ItemExtras, NewClipboardItem};

    #[test]
    fn opening_prefers_the_users_file_while_it_is_what_was_copied() {
        let dir = std::env::temp_dir().join(format!("recopy-open-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let (original, copy) = (dir.join("a.txt"), dir.join("copy.txt"));
        std::fs::write(&original, b"one").unwrap();
        std::fs::write(&copy, b"one").unwrap();
        let file = ResolvedFile {
            original: original.to_str().unwrap().into(),
            available: Some(copy.clone()),
        };
        assert_eq!(user_facing_path(&file), original);
        std::fs::write(&original, b"two").unwrap();
        assert_eq!(user_facing_path(&file), copy);
        std::fs::remove_file(&original).unwrap();
        assert_eq!(user_facing_path(&file), copy);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn files_that_do_not_answer_are_kept_as_references() {
        let paths = vec!["/Volumes/asleep/report.pdf".to_string()];
        let slow = || {
            std::thread::sleep(Duration::from_millis(200));
            None
        };
        let limit = Duration::from_millis(20);
        let Some(FileCapture::Files(kept)) = capture_within(limit, paths.clone(), slow).await
        else {
            panic!("the copy was lost");
        };
        assert_eq!(
            (kept.kind, kept.size, kept.snapshot_dir),
            (FileKind::Pdf, None, None)
        );
        assert_eq!(
            (kept.identity, kept.paths),
            (paths[0].clone().into(), paths.clone())
        );
        // An answer in time counts, also when it is that there is nothing to keep.
        let none = capture_within(Duration::from_secs(5), paths, || None).await;
        assert!(none.is_none());
    }

    #[tokio::test]
    async fn stuck_lookups_keep_their_slots() {
        static SLOTS: Semaphore = Semaphore::const_new(1);
        let limit = Duration::from_millis(20);
        let (release, stuck) = std::sync::mpsc::channel::<()>();
        let first = on_disk_within(limit, &SLOTS, move || stuck.recv().is_ok()).await;
        assert_eq!(first, None);
        assert_eq!(on_disk_within(limit, &SLOTS, || true).await, None);
        release.send(()).unwrap();
        let later = on_disk_within(Duration::from_secs(5), &SLOTS, || true).await;
        assert_eq!(later, Some(true));
    }

    async fn file_item(pool: &SqlitePool, path: &Path, kind: FileKind) -> String {
        let path = path.to_str().unwrap().to_string();
        let item = NewClipboardItem {
            content_type: ContentType::File,
            plain_text: path.clone(),
            rich_content: None,
            thumbnail: None,
            image_path: None,
            file_name: Some("a".into()),
            content_hash: path.clone(),
            file_path: Some(path),
            source_app: String::new(),
            source_app_name: String::new(),
            content_size: 1,
            extras: ItemExtras {
                file_kind: kind.as_str().into(),
                ..Default::default()
            },
        };
        queries::insert_item(pool, &item).await.unwrap()
    }

    #[tokio::test]
    async fn an_edited_copy_no_longer_stands_for_what_was_copied() {
        let pool = crate::db::test_pool().await;
        let root = std::env::temp_dir().join(format!("recopy-edited-{}", uuid::Uuid::new_v4()));
        let [kept, fresh] = ["kept", "fresh"].map(|name| {
            let dir = root.join(name);
            std::fs::create_dir_all(dir.join("0")).unwrap();
            std::fs::write(dir.join("0/report.txt"), b"original").unwrap();
            dir
        });
        let id = file_item(&pool, Path::new("/tmp/report.txt"), FileKind::Text).await;
        sqlx::query("UPDATE clipboard_items SET content_hash = 'hash', snapshot_dir = ?")
            .bind(kept.to_str())
            .execute(&pool)
            .await
            .unwrap();
        let found = || queries::find_and_bump_by_hash(&pool, "hash");

        release_edited_copies(&pool, "hash", &fresh).await.unwrap();
        assert_eq!(found().await.unwrap(), Some(id.clone()));
        std::fs::write(kept.join("0/report.txt"), b"edited!!").unwrap();
        release_edited_copies(&pool, "hash", &fresh).await.unwrap();
        assert_eq!(found().await.unwrap(), None);
        let location = location(&pool, &id).await.unwrap();
        assert_eq!(location.snapshot_dir.as_deref(), kept.to_str());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn a_file_copied_again_gets_its_present_size() {
        let pool = crate::db::test_pool().await;
        let [edited, other] = ["/a.txt", "/b.txt"].map(Path::new);
        let id = file_item(&pool, edited, FileKind::Other).await;
        let other = file_item(&pool, other, FileKind::Other).await;
        queries::update_file_facts(&pool, &id, "text", 5000)
            .await
            .unwrap();
        let item = queries::get_list_item(&pool, &id).await.unwrap().unwrap();
        assert_eq!((item.content_size, item.file_kind.as_str()), (5000, "text"));
        let other = queries::get_list_item(&pool, &other)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(other.content_size, 1);
    }

    #[tokio::test]
    async fn a_missing_thumbnail_is_drawn_and_stored_on_demand() {
        let pool = crate::db::test_pool().await;
        let path = std::env::temp_dir().join(format!("recopy-{}.png", uuid::Uuid::new_v4()));
        image::RgbImage::new(800, 400).save(&path).unwrap();
        let id = file_item(&pool, &path, FileKind::Image).await;

        let first = ensure_thumbnail(&pool, &id).await.unwrap().unwrap();
        assert!(!redraw_thumbnail(&pool, &id).await.unwrap());
        image::RgbImage::from_pixel(800, 400, image::Rgb([255, 0, 0]))
            .save(&path)
            .unwrap();
        assert!(redraw_thumbnail(&pool, &id).await.unwrap());
        let drawn = ensure_thumbnail(&pool, &id).await.unwrap().unwrap();
        assert_ne!(drawn, first);
        std::fs::remove_file(&path).unwrap();
        assert!(!redraw_thumbnail(&pool, &id).await.unwrap());
        assert_eq!(
            queries::get_thumbnail(&pool, &id).await.unwrap(),
            Some(drawn)
        );

        let lost = file_item(&pool, Path::new("/nowhere/b.png"), FileKind::Image).await;
        assert!(ensure_thumbnail(&pool, &lost).await.unwrap().is_none());
        assert!(WITHOUT_THUMBNAIL.lock().unwrap().contains(&lost));
        retry_thumbnail(&lost);
        assert!(!WITHOUT_THUMBNAIL.lock().unwrap().contains(&lost));
    }

    #[tokio::test]
    async fn a_page_nobody_can_draw_falls_back_to_file_information() {
        let pool = crate::db::test_pool().await;
        let path = std::env::temp_dir().join(format!("recopy-{}.docx", uuid::Uuid::new_v4()));
        std::fs::write(&path, b"not a document").unwrap();
        let id = file_item(&pool, &path, FileKind::Document).await;
        let preview = build_preview(&pool, &id).await.unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(preview.mode, PreviewMode::Info);
        assert!(!preview.missing);
    }
}

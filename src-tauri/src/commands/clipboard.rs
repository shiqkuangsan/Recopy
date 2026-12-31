use crate::clipboard::{
    self as clip_util,
    file_kind::FileKind,
    files::{CapturedFiles, SOURCE_MISSING, resolve},
    preview::PreviewMode,
};
use crate::commands::files as file_cmd;
use crate::db::{
    DbPool,
    models::{
        ClipboardItem, ContentType, ItemDetail, ItemExtras, NewClipboardItem, PreviewClosing,
        PreviewResponse, PreviewState,
    },
    queries,
};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{AppHandle, Emitter, Manager, State};

static HUD_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Counts preview requests: looking at a file takes time, and only the latest request may
/// change the window.
static PREVIEW_REQUEST: AtomicU64 = AtomicU64::new(0);

/// Make every preview still being prepared stale. Returns the number of the new request.
pub fn next_preview_request() -> u64 {
    PREVIEW_REQUEST.fetch_add(1, Ordering::SeqCst) + 1
}

/// Get clipboard items with optional filters.
#[tauri::command]
pub async fn get_clipboard_items(
    db: State<'_, DbPool>,
    content_type: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<ClipboardItem>, String> {
    let limit = limit.unwrap_or(50);
    let offset = offset.unwrap_or(0);
    let ct = content_type.as_deref();

    queries::get_items(&db.0, ct, limit, offset)
        .await
        .map_err(|e| e.to_string())
}

/// Get one list entry; `None` once the item is gone.
#[tauri::command]
pub async fn get_clipboard_item(
    db: State<'_, DbPool>,
    id: String,
) -> Result<Option<ClipboardItem>, String> {
    queries::get_list_item(&db.0, &id)
        .await
        .map_err(|e| e.to_string())
}

/// Search clipboard items.
#[tauri::command]
pub async fn search_clipboard_items(
    db: State<'_, DbPool>,
    query: String,
    content_type: Option<String>,
    limit: Option<i64>,
    favorites_only: Option<bool>,
) -> Result<Vec<ClipboardItem>, String> {
    let limit = limit.unwrap_or(50);
    let ct = content_type.as_deref();

    queries::search_items(&db.0, &query, ct, limit, favorites_only.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())
}

/// Internal helper to load full item detail from DB.
async fn load_item_detail(db: &DbPool, id: &str) -> Result<ItemDetail, String> {
    let row = queries::get_item_detail(&db.0, id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Item not found")?;

    let (
        content_type,
        plain_text,
        rich_content,
        image_path,
        file_path,
        file_name,
        content_size,
        note_title,
    ) = row;

    Ok(ItemDetail {
        id: id.to_string(),
        note_title,
        content_type,
        plain_text,
        rich_content,
        image_path,
        file_path,
        file_name,
        content_size,
        file: None,
        revision: 0,
    })
}

/// Get full item detail for preview (includes rich_content).
#[tauri::command]
pub async fn get_item_detail(db: State<'_, DbPool>, id: String) -> Result<ItemDetail, String> {
    load_item_detail(&db, &id).await
}

/// Best effort, in the background: startup cleanup catches whatever stays behind.
fn remove_owned_paths(paths: Vec<String>) {
    if !paths.is_empty() {
        tokio::task::spawn_blocking(move || {
            for path in paths {
                clip_util::storage::remove_owned(path.as_ref());
            }
        });
    }
}

/// Like remove_owned_paths, after deleting many rows: one of them may have been favorited
/// or copied again since the paths were listed, and then it is still there.
pub async fn remove_abandoned_paths(pool: &sqlx::SqlitePool, mut paths: Vec<String>) {
    if paths.is_empty() {
        return;
    }
    match queries::get_all_owned_paths(pool).await {
        Ok(owned) => {
            let owned: std::collections::HashSet<_> = owned.into_iter().collect();
            paths.retain(|path| !owned.contains(path));
            remove_owned_paths(paths);
        }
        Err(e) => log::warn!("Left files for the next startup cleanup: {}", e),
    }
}

/// Delete a clipboard item together with its original image and file copies.
#[tauri::command]
pub async fn delete_clipboard_item(db: State<'_, DbPool>, id: String) -> Result<(), String> {
    // Read before the row that names them is gone
    let owned = queries::get_owned_paths_by_id(&db.0, &id)
        .await
        .map_err(|e| e.to_string())?;

    queries::delete_item(&db.0, &id)
        .await
        .map_err(|e| e.to_string())?;
    remove_owned_paths(owned);
    Ok(())
}

/// Paste a clipboard item: write to system clipboard, optionally simulate Cmd+V.
#[tauri::command]
pub async fn paste_clipboard_item(
    app: AppHandle,
    db: State<'_, DbPool>,
    id: String,
    auto_paste: Option<bool>,
) -> Result<(), String> {
    let row = queries::get_item_by_id(&db.0, &id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Item not found")?;

    let (content_type, plain_text, rich_content, image_path, _file_path) = row;
    match content_type.as_str() {
        "image" => {
            let path = image_path.ok_or("Image original is unavailable")?;
            let bytes = tokio::fs::read(&path).await.map_err(|e| {
                log::warn!("Failed to read image {}: {}", path, e);
                SOURCE_MISSING
            })?;
            write_image(&app, bytes).await?;
        }
        "file" => {
            let paths = available_paths(&db, &id).await?;
            write_own(tauri_plugin_clipboard_x::write_files(paths)).await?;
        }
        "rich_text" if rich_content.is_some() => {
            let html = String::from_utf8_lossy(&rich_content.unwrap_or_default()).to_string();
            // write_html(text, html) — first arg is plain text fallback, second is HTML
            write_own(tauri_plugin_clipboard_x::write_html(plain_text, html)).await?;
        }
        _ => write_own(tauri_plugin_clipboard_x::write_text(plain_text)).await?,
    }

    mark_used(&db, id);
    if auto_paste.unwrap_or(true) {
        paste_and_hide(&app)?;
    }
    Ok(())
}

/// Paste the stored thumbnail, all that is left of a picture whose file is gone.
#[tauri::command]
pub async fn paste_thumbnail(
    app: AppHandle,
    db: State<'_, DbPool>,
    id: String,
) -> Result<(), String> {
    let bytes = queries::get_thumbnail(&db.0, &id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Thumbnail is unavailable")?;
    write_image(&app, bytes).await?;
    mark_used(&db, id);
    paste_and_hide(&app)
}

/// Record the use in the background: a paste must not wait for a busy database.
fn mark_used(db: &DbPool, id: String) {
    let pool = db.0.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = queries::mark_used(&pool, &id).await {
            log::warn!("Recording the use of item {} failed: {}", id, e);
        }
    });
}

/// Error of a paste that got as far as the clipboard: the system does not let Recopy
/// press Cmd+V.
#[cfg(target_os = "macos")]
const PASTE_NOT_ALLOWED: &str = "paste_not_allowed";

/// Send the paste keystroke to the previous app and hide the panel. Without permission
/// for that the panel stays open, so it can say so.
fn paste_and_hide(app: &AppHandle) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    if !may_post_keystrokes() {
        log::warn!("Accessibility permission is missing, cannot paste");
        return Err(PASTE_NOT_ALLOWED.into());
    }
    // Resign keyboard focus so the previous app receives the Cmd+V
    crate::platform::platform_resign_before_paste(app);
    simulate_paste();
    // Now hide the panel (via hide_main_window to emit recopy-hide event)
    crate::hide_main_window(app);
    Ok(())
}

/// Paste as plain text only (strip rich formatting).
#[tauri::command]
pub async fn paste_as_plain_text(
    app: AppHandle,
    db: State<'_, DbPool>,
    id: String,
) -> Result<(), String> {
    let row = queries::get_item_by_id(&db.0, &id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Item not found")?;

    let (_content_type, plain_text, _rich_content, _image_path, _file_path) = row;

    write_own(tauri_plugin_clipboard_x::write_text(plain_text)).await?;
    mark_used(&db, id);
    paste_and_hide(&app)
}

/// Copy exact plain text taken from an item without pasting or changing window focus.
#[tauri::command]
pub async fn copy_text_to_clipboard(
    db: State<'_, DbPool>,
    id: String,
    text: String,
) -> Result<(), String> {
    if text.is_empty() {
        return Err("Cannot copy empty text".to_string());
    }

    write_own(tauri_plugin_clipboard_x::write_text(text)).await?;
    mark_used(&db, id);
    Ok(())
}

fn normalize_note_title(title: &str) -> Result<String, String> {
    let trimmed = title.trim();
    if trimmed.chars().count() > 80
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
    {
        return Err("Note name must be a single line of at most 80 characters".into());
    }
    Ok(trimmed.to_string())
}

/// Save a note without modifying the content that will be copied or pasted.
#[tauri::command]
pub async fn set_note_title(
    app: AppHandle,
    db: State<'_, DbPool>,
    id: String,
    title: String,
) -> Result<String, String> {
    let title = normalize_note_title(&title)?;
    if !queries::update_note_title(&db.0, &id, &title)
        .await
        .map_err(|e| e.to_string())?
    {
        return Err("Item not found".into());
    }
    if let Some(preview) = app.try_state::<PreviewState>() {
        preview.update_note_title(&id, &title);
    }
    Ok(title)
}

/// Toggle favorite status of a clipboard item.
#[tauri::command]
pub async fn toggle_favorite(db: State<'_, DbPool>, id: String) -> Result<bool, String> {
    let current: (bool,) = sqlx::query_as("SELECT is_favorited FROM clipboard_items WHERE id = ?")
        .bind(&id)
        .fetch_one(&db.0)
        .await
        .map_err(|e| e.to_string())?;

    let new_val = !current.0;
    sqlx::query("UPDATE clipboard_items SET is_favorited = ? WHERE id = ?")
        .bind(new_val)
        .bind(&id)
        .execute(&db.0)
        .await
        .map_err(|e| e.to_string())?;

    Ok(new_val)
}

/// Write to the system clipboard without recording it as something the user copied.
async fn write_own(write: impl Future<Output = Result<(), String>>) -> Result<(), String> {
    crate::set_skip_next_clipboard_change();
    write.await.map_err(|e| {
        crate::clear_skip_next_clipboard_change();
        format!("Failed to write to the clipboard: {}", e)
    })
}

/// Put a picture on the clipboard as PNG, the one format every app takes.
async fn write_image(_app: &AppHandle, bytes: Vec<u8>) -> Result<(), String> {
    let png = if bytes.starts_with(b"\x89PNG") {
        bytes
    } else {
        tokio::task::spawn_blocking(move || clip_util::to_png(&bytes))
            .await
            .map_err(|e| e.to_string())??
    };
    #[cfg(target_os = "macos")]
    {
        write_own(crate::platform::platform_write_image_to_pasteboard(
            _app, png,
        ))
        .await
    }
    #[cfg(not(target_os = "macos"))]
    {
        // The plugin only reads images from disk.
        let file = std::env::temp_dir().join(format!("recopy-{}.png", uuid::Uuid::new_v4()));
        tokio::fs::write(&file, png)
            .await
            .map_err(|e| e.to_string())?;
        let path = file.to_string_lossy().to_string();
        let result = write_own(tauri_plugin_clipboard_x::write_image(path)).await;
        let _ = tokio::fs::remove_file(&file).await;
        result
    }
}

/// Where the item's files can be read now, skipping lost ones. An error if none is left:
/// a clipboard full of dead paths would look like a successful paste of nothing.
async fn available_paths(db: &DbPool, id: &str) -> Result<Vec<String>, String> {
    let location = queries::get_file_location(&db.0, id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Item not found")?;
    let paths: Vec<String> = file_cmd::for_action(move || {
        resolve(&location)
            .into_iter()
            .filter_map(|file| file.available)
            .map(|path| path.to_string_lossy().to_string())
            .collect()
    })
    .await?;
    if paths.is_empty() {
        return Err(SOURCE_MISSING.into());
    }
    Ok(paths)
}

/// Simulate Ctrl+V / Cmd+V paste via platform-specific mechanism.
fn simulate_paste() {
    #[cfg(target_os = "macos")]
    {
        simulate_paste_cgevent();
    }
    #[cfg(target_os = "windows")]
    {
        crate::platform::simulate_paste_keys();
    }
}

/// Whether the Accessibility permission is granted. If not, asks for it, which also puts
/// Recopy in the list in System Settings; the system shows its own prompt only once.
#[cfg(target_os = "macos")]
fn may_post_keystrokes() -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightPostEventAccess() -> bool;
        fn CGRequestPostEventAccess() -> bool;
    }
    unsafe { CGPreflightPostEventAccess() || CGRequestPostEventAccess() }
}

/// Simulate Cmd+V using macOS CGEvent API (CoreGraphics).
/// Uses CGEventSource(combinedSessionState) for reliable event delivery,
/// adds left-Command flag (0x000008) for Emacs-style app compatibility,
/// and suppresses local keyboard events during paste (matching Maccy/Clipy).
/// Requires Accessibility permission, see `may_post_keystrokes`.
#[cfg(target_os = "macos")]
fn simulate_paste_cgevent() {
    use std::ffi::c_void;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceCreate(state_id: u32) -> *mut c_void;
        fn CGEventSourceSetLocalEventsFilterDuringSuppressionState(
            source: *mut c_void,
            filter: u32,
            state: u32,
        );
        fn CGEventCreateKeyboardEvent(
            source: *const c_void,
            virtual_key: u16,
            key_down: bool,
        ) -> *mut c_void;
        fn CGEventPost(tap: u32, event: *const c_void);
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
    }

    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    const VK_ANSI_V: u16 = 0x09;
    const CG_SESSION_EVENT_TAP: u32 = 1; // cgAnnotatedSessionEventTap
    const CG_EVENT_FLAG_MASK_COMMAND: u64 = 1 << 20; // 0x00100000
    // Left-Command physical key flag — required by some apps (e.g. Emacs).
    // See: https://github.com/TermiT/Flycut/pull/18
    const NX_DEVICELCMDKEYMASK: u64 = 0x000008;
    const CMD_FLAGS: u64 = CG_EVENT_FLAG_MASK_COMMAND | NX_DEVICELCMDKEYMASK;

    // CGEventSourceStateID: combinedSessionState = 0
    const COMBINED_SESSION_STATE: u32 = 0;
    // Event filter: permit local mouse events + system-defined events
    const PERMIT_LOCAL_MOUSE_AND_SYSTEM: u32 = 0x01 | 0x04; // permitLocalMouseEvents | permitSystemDefinedEvents
    // Suppression state: eventSuppressionStateSuppressionInterval = 1
    const SUPPRESSION_INTERVAL: u32 = 1;

    unsafe {
        // Create event source with combined session state for reliable delivery
        let source = CGEventSourceCreate(COMBINED_SESSION_STATE);
        if source.is_null() {
            log::warn!("CGEvent: failed to create event source, falling back to null source");
        } else {
            // Suppress local keyboard events during paste to avoid interference
            CGEventSourceSetLocalEventsFilterDuringSuppressionState(
                source,
                PERMIT_LOCAL_MOUSE_AND_SYSTEM,
                SUPPRESSION_INTERVAL,
            );
        }

        // Simplified sequence: V↓ with Cmd flag → V↑ with Cmd flag
        // The flag approach is how Maccy/Clipy/CopyQ all do it — no separate Cmd key events needed
        let v_down = CGEventCreateKeyboardEvent(source, VK_ANSI_V, true);
        if v_down.is_null() {
            if !source.is_null() {
                CFRelease(source);
            }
            log::warn!("CGEvent: failed to create key-down event");
            return;
        }
        CGEventSetFlags(v_down, CMD_FLAGS);

        let v_up = CGEventCreateKeyboardEvent(source, VK_ANSI_V, false);
        if v_up.is_null() {
            CFRelease(v_down);
            if !source.is_null() {
                CFRelease(source);
            }
            log::warn!("CGEvent: failed to create key-up event");
            return;
        }
        CGEventSetFlags(v_up, CMD_FLAGS);

        CGEventPost(CG_SESSION_EVENT_TAP, v_down);
        CGEventPost(CG_SESSION_EVENT_TAP, v_up);

        CFRelease(v_down);
        CFRelease(v_up);
        if !source.is_null() {
            CFRelease(source);
        }
    }
}

/// Get favorited items, optionally filtered by content type.
#[tauri::command]
pub async fn get_favorited_items(
    db: State<'_, DbPool>,
    content_type: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<ClipboardItem>, String> {
    queries::get_favorited_items(
        &db.0,
        content_type.as_deref(),
        limit.unwrap_or(200),
        offset.unwrap_or(0),
    )
    .await
    .map_err(|e| e.to_string())
}

// ---- Settings commands ----

/// Get all settings, and `reduce_transparency`, which is the system's.
#[tauri::command]
pub async fn get_settings(
    app: AppHandle,
    db: State<'_, DbPool>,
) -> Result<serde_json::Value, String> {
    let settings = queries::get_all_settings(&db.0)
        .await
        .map_err(|e| e.to_string())?;

    let mut map = serde_json::Map::new();
    for (key, value) in settings {
        map.insert(key, serde_json::Value::String(value));
    }
    map.insert(
        "reduce_transparency".into(),
        crate::platform::reduces_transparency(&app).into(),
    );
    Ok(serde_json::Value::Object(map))
}

/// Get a single setting value.
#[tauri::command]
pub async fn get_setting(db: State<'_, DbPool>, key: String) -> Result<Option<String>, String> {
    queries::get_setting(&db.0, &key)
        .await
        .map_err(|e| e.to_string())
}

/// Set a setting value.
#[tauri::command]
pub async fn set_setting(
    app: AppHandle,
    db: State<'_, DbPool>,
    key: String,
    value: String,
) -> Result<(), String> {
    queries::set_setting(&db.0, &key, &value)
        .await
        .map_err(|e| e.to_string())?;

    if let Some(cache) = app.try_state::<crate::db::SettingsCache>() {
        cache.set(key.clone(), value.clone());
    }

    // Dynamically switch window effects when theme or vibrancy changes
    if key == "theme" {
        update_window_effects_for_theme(&app, &value);
    } else if key == "vibrancy" {
        let theme = crate::cached_setting(&app, "theme", "system");
        update_window_effects_for_theme(&app, &theme);
    }

    Ok(())
}

/// Unregister the current global shortcut (used during shortcut recording).
#[tauri::command]
pub async fn unregister_shortcut(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    app.global_shortcut()
        .unregister_all()
        .map_err(|e| e.to_string())
}

/// Re-register the global shortcut from DB settings.
#[tauri::command]
pub async fn register_shortcut(app: AppHandle, db: State<'_, DbPool>) -> Result<(), String> {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

    let shortcut = queries::get_setting(&db.0, "shortcut")
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| "CommandOrControl+Shift+V".to_string());

    // Unregister all existing shortcuts before registering new one
    app.global_shortcut()
        .unregister_all()
        .map_err(|e| e.to_string())?;

    let app_handle = app.clone();
    app.global_shortcut()
        .on_shortcut(shortcut.as_str(), move |_app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                if crate::platform::platform_is_visible(&app_handle) {
                    crate::hide_main_window(&app_handle);
                } else {
                    crate::show_main_window(&app_handle);
                }
            }
        })
        .map_err(|e| e.to_string())
}

/// Tell the panel that many items changed: without an id it reloads its list.
fn emit_bulk_change(app: &AppHandle) {
    let _ = app.emit("clipboard-changed", serde_json::json!({}));
}

/// Clear all clipboard history (preserve favorites), including stored images and file copies.
#[tauri::command]
pub async fn clear_history(app: AppHandle, db: State<'_, DbPool>) -> Result<i64, String> {
    // Read before the rows that name them are gone
    let owned = queries::get_non_favorited_owned_paths(&db.0)
        .await
        .map_err(|e| e.to_string())?;

    let count = queries::clear_history(&db.0)
        .await
        .map_err(|e| e.to_string())?;
    emit_bulk_change(&app);
    remove_abandoned_paths(&db.0, owned).await;
    Ok(count)
}

/// Run retention cleanup based on current settings, including stored images and file copies.
#[tauri::command]
pub async fn run_retention_cleanup(app: AppHandle, db: State<'_, DbPool>) -> Result<i64, String> {
    let policy = queries::get_setting(&db.0, "retention_policy")
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| "unlimited".to_string());

    let days = queries::get_setting(&db.0, "retention_days")
        .await
        .map_err(|e| e.to_string())?
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);

    let count = queries::get_setting(&db.0, "retention_count")
        .await
        .map_err(|e| e.to_string())?
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);

    // Read before the rows that name them are gone
    let owned = queries::get_retention_overflow_owned_paths(&db.0, &policy, days, count)
        .await
        .map_err(|e| e.to_string())?;

    let deleted = queries::cleanup_by_retention(&db.0, &policy, days, count)
        .await
        .map_err(|e| e.to_string())?;
    emit_bulk_change(&app);
    remove_abandoned_paths(&db.0, owned).await;
    Ok(deleted)
}

/// Delete stored images and file copies that no item refers to.
/// Called once at startup as a best-effort GC; errors are only logged, never fatal.
pub async fn cleanup_orphan_files(app: &AppHandle) {
    let app_data_dir = match app.path().app_data_dir() {
        Ok(d) => d,
        Err(e) => {
            log::warn!("cleanup_orphan_files: could not get app_data_dir: {}", e);
            return;
        }
    };

    let pool = match app.try_state::<crate::db::DbPool>() {
        Some(p) => p,
        None => return,
    };

    let known_paths: std::collections::HashSet<String> =
        match queries::get_all_owned_paths(&pool.0).await {
            Ok(paths) => paths.into_iter().collect(),
            Err(e) => {
                log::warn!("cleanup_orphan_files: failed to query DB: {}", e);
                return;
            }
        };

    let scan = tokio::task::spawn_blocking(move || {
        clip_util::storage::remove_orphans(&app_data_dir, &known_paths)
    })
    .await;
    match scan {
        Ok(0) => {}
        Ok(removed) => log::info!("cleanup_orphan_files: removed {} orphan(s)", removed),
        Err(error) => log::warn!("Orphan cleanup worker failed: {}", error),
    }
}

/// Show the preview window with adaptive sizing based on content.
/// Loads item detail from DB, calculates window size, stores in PreviewState.
/// Preview position adapts to panel_position: above (bottom), below (top),
/// right of (left), or left of (right) the main panel.
#[tauri::command]
pub async fn show_preview_window(
    app: AppHandle,
    db: State<'_, DbPool>,
    preview_state: State<'_, PreviewState>,
    closing: State<'_, PreviewClosing>,
    id: String,
) -> Result<(), String> {
    let request = next_preview_request();
    // Cancel any in-progress close animation
    closing.0.store(false, std::sync::atomic::Ordering::SeqCst);

    let mut detail = load_item_detail(&db, &id).await?;
    if detail.content_type == "file" {
        let file = file_cmd::build_preview(&db.0, &id).await?;
        // The configured `**` scope leaves out hidden directories. Allow this one file
        // instead of all of them.
        if let Some(path) = &file.path
            && let Err(e) = app.asset_protocol_scope().allow_file(path)
        {
            log::warn!("Failed to allow a file for preview: {}", e);
        }
        detail.file = Some(file);
    }

    let panel_position = crate::cached_setting(&app, "panel_position", "bottom");

    // Calculate available space for preview based on panel position
    let gap = 24.0; // 8px gap + 16px margin
    // Menu bar / notch height: preview must not extend above the menu bar
    let top_safe = crate::platform::platform_preview_top_inset_async(&app).await?;
    let (available_w, available_h) = (|| -> Option<(f64, f64)> {
        let preview_win = app.get_webview_window("preview")?;
        let monitor = preview_win.current_monitor().ok()??;
        let scale = monitor.scale_factor();
        let screen_w = monitor.size().width as f64 / scale;
        let screen_h = monitor.size().height as f64 / scale;
        let mon_x = monitor.position().x as f64 / scale;
        let mon_y = monitor.position().y as f64 / scale;

        let main_win = app.get_webview_window("main")?;
        let main_pos = main_win.outer_position().ok()?;
        let main_size = main_win.outer_size().ok()?;
        let panel_x = main_pos.x as f64 / scale;
        let panel_y = main_pos.y as f64 / scale;
        let panel_w = main_size.width as f64 / scale;
        let panel_h = main_size.height as f64 / scale;

        match panel_position.as_str() {
            "top" => {
                let avail_h = (mon_y + screen_h) - (panel_y + panel_h) - gap;
                Some((screen_w, avail_h))
            }
            "left" => {
                let avail_w = (mon_x + screen_w) - (panel_x + panel_w) - gap;
                Some((avail_w, screen_h - top_safe - 8.0))
            }
            "right" => {
                let avail_w = panel_x - mon_x - gap;
                Some((avail_w, screen_h - top_safe - 8.0))
            }
            _ => {
                // "bottom": space above panel, minus menu bar / notch area
                // 4px breathing room from menu bar + 8px gap to panel
                let avail_h = panel_y - (mon_y + top_safe + 4.0) - 8.0;
                Some((screen_w, avail_h))
            }
        }
    })()
    .unwrap_or((1920.0, 800.0));

    if PREVIEW_REQUEST.load(Ordering::SeqCst) != request {
        return Ok(());
    }

    let (width, height) = calculate_preview_size(&detail, available_w, available_h);

    // Store in state so PreviewPage can poll via get_current_preview
    preview_state.open(detail);

    // Resolve window theme: None for system, Some for explicit
    let window_theme = {
        let theme_str = crate::cached_setting(&app, "theme", "system");
        match theme_str.as_str() {
            "light" => Some(tauri::Theme::Light),
            "dark" => Some(tauri::Theme::Dark),
            _ => None,
        }
    };

    // Show window with adaptive size and position
    crate::show_preview_window_impl(&app, width, height, &panel_position, window_theme);

    Ok(())
}

/// Hide the preview window.
#[tauri::command]
pub fn hide_preview_window(app: AppHandle) {
    crate::hide_preview(&app);
}

/// Get the current preview item detail + closing animation flag.
/// Called by PreviewPage via polling to detect content changes and close animation.
#[tauri::command]
pub fn get_current_preview(
    preview_state: State<'_, PreviewState>,
    closing: State<'_, PreviewClosing>,
    known_id: Option<String>,
    known_revision: Option<u64>,
) -> Result<PreviewResponse, String> {
    Ok(preview_state.snapshot(
        known_id.as_deref(),
        known_revision.unwrap_or(0),
        closing.0.load(std::sync::atomic::Ordering::SeqCst),
    ))
}

/// Animate preview close: set closing flag, wait for CSS animation, then hide.
#[tauri::command]
pub async fn animate_close_preview(
    app: AppHandle,
    closing: State<'_, PreviewClosing>,
) -> Result<(), String> {
    // Prevent double-close
    if closing.0.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }

    next_preview_request();

    // Signal frontend to play exit animation. The flag alone would reach the page
    // on its next poll (up to 100ms late), so also push it via eval right away.
    closing.0.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(preview) = app.get_webview_window("preview") {
        let _ = preview.eval("window.__recopyPreviewClose?.()");
    }
    crate::platform::platform_fade_out_preview(&app);

    // Wait for the exit animation to complete
    tokio::time::sleep(std::time::Duration::from_millis(
        crate::platform::motion::PREVIEW_EXIT_MS,
    ))
    .await;

    // Guard: if show_preview reopened during the sleep, closing flag was cleared — abort
    if !closing.0.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(());
    }

    // Hide the window
    crate::hide_preview(&app);

    // Clear flag
    closing.0.store(false, std::sync::atomic::Ordering::SeqCst);

    Ok(())
}

/// Calculate adaptive window size based on content type and available space.
/// `available_w` / `available_h` = space adjacent to the main panel where preview appears.
fn calculate_preview_size(detail: &ItemDetail, available_w: f64, available_h: f64) -> (f64, f64) {
    // Image/file layout: title bar (py-1.5*2 + text ≈ 28) + bottom padding pb-2 (8)
    let img_chrome_y = 36.0; // title bar + bottom pad
    let img_chrome_x = 16.0; // px-2 left + right = 8*2
    // Padding for text types: outer p-3 (24) + ReadableCard p-4 (32) = 56
    let text_pad = 56.0;
    let content_width = 600.0;
    let line_height = 22.75; // text-sm (14px) leading-relaxed (1.625)
    let min_h = 240.0;
    let max_w = available_w * 0.7;
    let max_h = available_h.max(min_h);

    /// Scale image to fit max bounds (Quick Look style).
    fn fit_image(iw: u32, ih: u32, max_w: f64, max_h: f64, min_h: f64) -> (f64, f64) {
        let scale = (max_w / iw as f64).min(max_h / ih as f64).min(1.0);
        let win_w = (iw as f64 * scale).max(300.0);
        let win_h = (ih as f64 * scale).max(min_h);
        (win_w, win_h)
    }

    match detail.content_type.as_str() {
        "image" => {
            if let Some(ref path) = detail.image_path
                && let Some((w, h)) = clip_util::image_file_dimensions(path.as_ref())
            {
                let (iw, ih) = fit_image(w, h, max_w - img_chrome_x, max_h - img_chrome_y, min_h);
                return (iw + img_chrome_x, ih + img_chrome_y);
            }
            (600.0, 480.0)
        }
        "plain_text" => {
            let effective_lines =
                estimate_display_lines(&detail.plain_text, content_width - text_pad);
            let height = (effective_lines as f64 * line_height + text_pad).clamp(min_h, max_h);
            (content_width, height)
        }
        "rich_text" => {
            let text = &detail.plain_text;
            let effective_lines = if text.is_empty() {
                10
            } else {
                estimate_display_lines(text, content_width - text_pad)
            };
            let height = (effective_lines as f64 * line_height + text_pad).clamp(min_h, max_h);
            (content_width, height)
        }
        "file" => {
            let info = (400.0, 300.0 + img_chrome_y);
            let Some(file) = &detail.file else {
                return info;
            };
            match file.mode {
                PreviewMode::Image | PreviewMode::Video | PreviewMode::Page => {
                    let Some((w, h)) = file.dimensions else {
                        return (600.0, 480.0);
                    };
                    let (w, h) = fit_image(w, h, max_w - img_chrome_x, max_h - img_chrome_y, min_h);
                    (w + img_chrome_x, h + img_chrome_y)
                }
                PreviewMode::Pdf => {
                    let ratio = file.dimensions.map_or(0.75, |(w, h)| w as f64 / h as f64);
                    let width = (max_h - img_chrome_y) * ratio + img_chrome_x;
                    (width.clamp(560.0, 1000.0).min(max_w), max_h)
                }
                PreviewMode::Audio => (420.0, 220.0),
                PreviewMode::Text | PreviewMode::Markdown => {
                    let width = 720.0_f64.min(max_w);
                    let text = file.text.as_ref().map_or("", |text| &text.content);
                    let lines = estimate_display_lines(text, width - text_pad) as f64;
                    let height = lines * line_height + text_pad + img_chrome_y;
                    (width, height.clamp(min_h, max_h))
                }
                PreviewMode::Table => {
                    let text = file.text.as_ref().map_or("", |text| &text.content);
                    // TablePreview's cells, header included: text-sm (20) + py-1.5 (12) + border (1)
                    let height = text.lines().count() as f64 * 33.0 + text_pad + img_chrome_y;
                    (860.0_f64.min(max_w), height.clamp(min_h, max_h))
                }
                PreviewMode::List => {
                    let count = file
                        .entries
                        .as_ref()
                        .map_or(0, |entries| entries.items.len());
                    let height = count as f64 * 30.0 + img_chrome_y + 24.0;
                    (520.0_f64.min(max_w), height.clamp(min_h, max_h))
                }
                PreviewMode::Info => info,
            }
        }
        "link" => {
            let effective_lines =
                estimate_display_lines(&detail.plain_text, content_width - text_pad);
            let height = (effective_lines as f64 * line_height + text_pad).clamp(min_h, 240.0);
            (content_width, height)
        }
        _ => (content_width, 480.0),
    }
}

/// Estimate total display lines accounting for word-wrap.
/// Uses average char width of ~7.2px for monospace font at text-sm size.
fn estimate_display_lines(text: &str, available_width: f64) -> usize {
    let char_width = 7.2; // approximate width of monospace char at 14px
    let chars_per_line = (available_width / char_width).floor() as usize;
    if chars_per_line == 0 {
        return text.lines().count().max(1);
    }

    let mut total_lines = 0;
    for line in text.lines() {
        // CJK characters take two columns
        let char_count: usize = line.chars().map(|c| 1 + usize::from(c >= '\u{2e80}')).sum();
        if char_count == 0 {
            total_lines += 1; // empty line still takes 1 row
        } else {
            // How many visual lines does this line wrap into?
            total_lines += char_count.div_ceil(chars_per_line);
        }
    }
    total_lines.max(1)
}

/// Hide the main window (works with NSPanel on macOS).
#[tauri::command]
pub fn hide_window(app: AppHandle) {
    crate::hide_main_window(&app);
}

/// Quit the application from a non-tray UI entry point.
#[tauri::command]
pub fn quit_app(app: AppHandle) {
    app.exit(0);
}

/// Show copy HUD: hide main window, display a centered HUD briefly.
#[tauri::command]
pub fn show_copy_hud(app: AppHandle) {
    // Hide main window first (via hide_main_window to emit recopy-hide event)
    crate::hide_main_window(&app);

    // Position HUD at screen center
    if let Some(hud) = app.get_webview_window("hud")
        && let Ok(Some(monitor)) = hud.current_monitor()
    {
        let size = monitor.size();
        let pos = monitor.position();
        let scale = monitor.scale_factor();
        let screen_w = size.width as f64 / scale;
        let screen_h = size.height as f64 / scale;
        let hud_w = 140.0;
        let hud_h = 140.0;
        let x = pos.x as f64 / scale + (screen_w - hud_w) / 2.0;
        let y = pos.y as f64 / scale + (screen_h - hud_h) / 2.0;
        let _ = hud.set_position(tauri::Position::Logical(tauri::LogicalPosition::new(x, y)));
    }

    // Show HUD panel (non-activating on macOS) and replay its CSS entrance.
    crate::platform::platform_show_hud(&app);
    if let Some(hud) = app.get_webview_window("hud") {
        let _ = hud.eval("window.__recopyHudShow?.()");
    }

    // Hold, fade out, then hide (generation counter prevents stale timers).
    let generation = HUD_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let app_clone = app.clone();
    std::thread::spawn(move || {
        use crate::platform::motion::{HUD_FADE_OUT_MS, HUD_HOLD_MS};
        std::thread::sleep(std::time::Duration::from_millis(HUD_HOLD_MS));
        if HUD_GENERATION.load(Ordering::SeqCst) != generation {
            return;
        }
        crate::platform::platform_fade_out_hud(&app_clone);
        std::thread::sleep(std::time::Duration::from_millis(HUD_FADE_OUT_MS));
        if HUD_GENERATION.load(Ordering::SeqCst) == generation {
            crate::platform::platform_hide_hud(&app_clone);
        }
    });
}

/// Pop up a native context menu at the pointer; resolves to the chosen entry's id.
/// macOS only: other platforms draw their menu in the page.
#[tauri::command]
pub async fn show_context_menu(
    app: AppHandle,
    items: Vec<Option<crate::platform::MenuEntry>>,
) -> Result<Option<String>, String> {
    #[cfg(target_os = "macos")]
    {
        crate::platform::platform_show_context_menu(&app, items).await
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, items);
        Err("Native context menus are only available on macOS".to_string())
    }
}

/// Open the settings window.
#[tauri::command]
pub async fn open_settings_window(app: AppHandle, db: State<'_, DbPool>) -> Result<(), String> {
    let theme_setting = crate::db::queries::get_setting(&db.0, "theme")
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "system".to_string());
    let window_theme = match theme_setting.as_str() {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    };
    crate::open_settings_window_impl(&app, window_theme);
    Ok(())
}

/// What the monitor read from the system clipboard.
pub struct CapturedClipboard {
    pub content_type: ContentType,
    /// Identifies the content; for images, the original itself.
    pub content: Vec<u8>,
    pub plain_text: String,
    pub rich_content: Option<Vec<u8>>,
    pub files: Option<CapturedFiles>,
}

impl CapturedClipboard {
    pub fn new(content_type: ContentType, content: Vec<u8>, plain_text: String) -> Self {
        Self {
            content_type,
            content,
            plain_text,
            rich_content: None,
            files: None,
        }
    }
}

/// Process and store a new clipboard entry from the monitoring system.
/// Called internally, not directly from frontend.
pub async fn process_clipboard_change(
    app: &AppHandle,
    captured: CapturedClipboard,
) -> Result<Option<String>, String> {
    let snapshot = captured
        .files
        .as_ref()
        .and_then(|files| files.snapshot_dir.clone());
    let reference = captured
        .files
        .as_ref()
        .filter(|files| files.snapshot_dir.is_none())
        .map(|files| (files.kind, files.size));
    let result = store_captured(app, captured).await;
    // A reference is recognized by its path, so the file may be a different one by now.
    if let Some((kind, size)) = reference
        && let Ok(Some((id, false))) = &result
    {
        refresh_reference(app, id, kind, size).await;
    }
    // A copy made for this capture belongs to nobody unless a new item took it. After an
    // error that is not certain; the cleanup at the next start decides.
    if let Some(dir) = snapshot
        && matches!(result, Ok(None | Some((_, false))))
    {
        remove_owned_paths(vec![dir.to_string_lossy().to_string()]);
    }
    result.map(|stored| stored.map(|(id, _)| id))
}

/// Record what a file is like now that it was copied again.
async fn refresh_reference(app: &AppHandle, id: &str, kind: FileKind, size: Option<u64>) {
    let pool = app.state::<DbPool>().0.clone();
    if let Some(size) = size
        && let Err(e) = queries::update_file_facts(&pool, id, kind.as_str(), size as i64).await
    {
        log::warn!("Failed to update a file's size: {}", e);
    }
    if !kind.has_thumbnail() {
        return;
    }
    let (app, id) = (app.clone(), id.to_string());
    tauri::async_runtime::spawn(async move {
        match file_cmd::redraw_thumbnail(&pool, &id).await {
            Ok(true) => {
                let _ = app.emit(
                    "clipboard-changed",
                    serde_json::json!({ "id": id, "redrawn": true }),
                );
            }
            Ok(false) => {}
            Err(e) => log::warn!("Failed to redraw thumbnail: {}", e),
        }
    });
}

/// Returns the item's id and whether it is a new one.
async fn store_captured(
    app: &AppHandle,
    captured: CapturedClipboard,
) -> Result<Option<(String, bool)>, String> {
    let CapturedClipboard {
        content_type,
        content,
        plain_text,
        rich_content,
        files,
    } = captured;
    let db = app.state::<DbPool>();

    let payload_bytes = clip_util::payload_size(&content, rich_content.as_deref());

    // Compute hash for dedup
    let hash =
        clip_util::content_identity(content_type.as_str(), &content, rich_content.as_deref());

    if let Some(fresh) = files.as_ref().and_then(|files| files.snapshot_dir.as_ref()) {
        file_cmd::release_edited_copies(&db.0, &hash, fresh).await?;
    }

    // Dedup check
    if let Some(existing_id) = queries::find_and_bump_by_hash(&db.0, &hash)
        .await
        .map_err(|e| e.to_string())?
    {
        log::info!("Duplicate content detected, bumped item {}", existing_id);
        file_cmd::retry_thumbnail(&existing_id);
        return Ok(Some((existing_id, false)));
    }

    // Preserve exact pre-v2 records and their notes/favorites without rewriting history.
    if let Some(existing_id) = queries::find_and_bump_legacy(
        &db.0,
        &clip_util::compute_hash(&content),
        content_type.as_str(),
        rich_content.as_deref(),
    )
    .await
    .map_err(|e| e.to_string())?
    {
        return Ok(Some((existing_id, false)));
    }

    let mut extras = ItemExtras::default();
    let mut thumbnail = None;
    let mut image_path = None;
    if content_type == ContentType::Image {
        // Decoding is memory-hungry: the permit travels through the workers so that a
        // cancelled capture cannot release it early.
        let permit = clip_util::resources::THUMBNAIL_SLOTS
            .acquire()
            .await
            .map_err(|e| e.to_string())?;
        let (permit, content, analysis) = tokio::task::spawn_blocking(move || {
            let analysis = clip_util::analyze_image(&content);
            (permit, content, analysis)
        })
        .await
        .map_err(|e| format!("Image analysis task failed: {}", e))?;

        // The same picture in another container, e.g. a synced copy of a screenshot
        if let Some(pixels) = &analysis.pixel_hash
            && let Some(existing_id) = queries::find_and_bump_by_pixels(&db.0, pixels)
                .await
                .map_err(|e| e.to_string())?
        {
            log::info!("Duplicate image detected, bumped item {}", existing_id);
            return Ok(Some((existing_id, false)));
        }
        extras.pixel_hash = analysis.pixel_hash;

        let app_data = app.path().app_data_dir().map_err(|e| e.to_string())?;
        let (thumb, path) = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            clip_util::storage::store_image(&app_data, &content, analysis.thumbnail)
        })
        .await
        .map_err(|e| format!("Image preparation task failed: {}", e))??;
        thumbnail = thumb;
        image_path = Some(path);
    }

    let mut content_size = payload_bytes as i64;
    let mut file_path = None;
    let mut file_name = None;
    let mut wants_thumbnail = false;
    if let Some(files) = files {
        content_size = files.size.unwrap_or(0) as i64;
        file_name = Some(files.file_name());
        file_path = files.paths.first().cloned();
        wants_thumbnail = files.kind.has_thumbnail();
        extras.file_kind = files.kind.as_str().into();
        extras.file_paths = files.paths_json();
        extras.snapshot_dir = files
            .snapshot_dir
            .map(|dir| dir.to_string_lossy().to_string());
    }

    let new_item = NewClipboardItem {
        content_type,
        plain_text,
        rich_content,
        thumbnail,
        image_path,
        file_path,
        file_name,
        source_app: String::new(),      // TODO: M1-8
        source_app_name: String::new(), // TODO: M1-8
        content_size,
        content_hash: hash,
        extras,
    };

    let id = clip_util::storage::insert_captured_item(&db.0, &new_item).await?;

    log::info!(
        "New clipboard item stored: {} ({})",
        id,
        new_item.content_type.as_str()
    );

    // Background: draw the file now, while it is still there. Cards that get no thumbnail
    // here ask again when they become visible.
    if wants_thumbnail {
        let pool = db.0.clone();
        let id = id.clone();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            match file_cmd::ensure_thumbnail(&pool, &id).await {
                // Notify frontend to refresh with the new thumbnail
                Ok(Some(_)) => {
                    let _ = app.emit("clipboard-changed", serde_json::json!({ "id": id }));
                }
                Ok(None) => {}
                Err(e) => log::warn!("Failed to update thumbnail: {}", e),
            }
        });
    }

    Ok(Some((id, true)))
}

/// Whether the OS appearance is light, for the "system" theme. macOS reads the
/// global AppleInterfaceStyle; `None` where Recopy has no cheap way to ask.
/// Runs on the main thread each time the panel opens, so it must stay in-process.
pub fn system_prefers_light() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSUserDefaults, ns_string};

        let style =
            NSUserDefaults::standardUserDefaults().stringForKey(ns_string!("AppleInterfaceStyle"));
        Some(!style.is_some_and(|style| style.to_string().contains("Dark")))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// The settings page's --color-background for a known appearance; `None`
/// (unknown system appearance) leaves the platform's default window colour.
/// macOS 26+ draws the title bar over the window background, so this must
/// track every theme change, not just window creation.
pub fn settings_window_background(is_light: Option<bool>) -> Option<tauri::window::Color> {
    #[cfg(target_os = "macos")]
    if crate::platform::supports_liquid_glass() {
        return is_light.map(|light| {
            if light {
                tauri::window::Color(0xFF, 0xFF, 0xFF, 0xFF)
            } else {
                tauri::window::Color(0x1E, 0x1E, 0x1E, 0xFF)
            }
        });
    }
    is_light.map(|light| {
        if light {
            tauri::window::Color(0xF4, 0xF4, 0xF5, 0xFF) // zinc-100
        } else {
            tauri::window::Color(0x09, 0x09, 0x0B, 0xFF) // zinc-950
        }
    })
}

/// (locked window theme, resolved light appearance, vibrancy) last applied to the windows.
type AppliedAppearance = (Option<tauri::Theme>, bool, bool);
static APPLIED_APPEARANCE: std::sync::Mutex<Option<AppliedAppearance>> =
    std::sync::Mutex::new(None);

/// Update window visual effects to match the given theme. Always runs on the main thread
/// (at once when already there), so overlapping updates cannot leave APPLIED_APPEARANCE
/// describing a different appearance than the windows show.
pub fn update_window_effects_for_theme(app: &AppHandle, theme: &str) {
    let (handle, theme) = (app.clone(), theme.to_string());
    if let Err(e) = app.run_on_main_thread(move || apply_window_effects(&handle, &theme)) {
        log::warn!("Failed to schedule window effects: {}", e);
    }
}

/// Applying replaces the native glass view of three windows, so an unchanged appearance
/// returns early: this runs before every panel open.
fn apply_window_effects(app: &AppHandle, theme: &str) {
    let is_system = !matches!(theme, "light" | "dark");
    // Off: solid CSS backgrounds instead of native materials, whose colours depend on
    // the desktop wallpaper.
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    let vibrancy = crate::vibrancy_enabled(app);

    let is_light = match theme {
        "light" => true,
        "dark" => false,
        _ => system_prefers_light().unwrap_or(false),
    };

    // When theme is "system", use None so WebView's prefers-color-scheme
    // follows the OS and fires change events automatically.
    // When theme is explicit "light"/"dark", lock the window theme.
    let window_theme = if is_system {
        None
    } else if is_light {
        Some(tauri::Theme::Light)
    } else {
        Some(tauri::Theme::Dark)
    };

    let appearance = (window_theme, is_light, vibrancy);
    {
        let mut applied = APPLIED_APPEARANCE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *applied == Some(appearance) {
            return;
        }
        *applied = Some(appearance);
    }

    if let Some(main_window) = app.get_webview_window("main") {
        // Windows native window effects leave inconsistent transparent edge
        // artifacts on the panel. Keep native vibrancy on macOS only; Windows
        // uses the React-drawn bg-background fallback.
        #[cfg(target_os = "macos")]
        {
            use tauri::window::Effect;

            let fallback = if is_light {
                Effect::Sidebar
            } else {
                Effect::HudWindow
            };
            let effects = crate::platform::glass_effects(fallback, "main");
            let _ = main_window.set_effects(vibrancy.then_some(effects));
        }
        let _ = main_window.set_theme(window_theme);
    }

    // Also update settings and preview window themes if open
    if let Some(settings_window) = app.get_webview_window("settings") {
        let _ = settings_window.set_theme(window_theme);
        let known_light = if is_system {
            system_prefers_light()
        } else {
            Some(is_light)
        };
        let _ = settings_window.set_background_color(settings_window_background(known_light));
        #[cfg(target_os = "macos")]
        if crate::platform::supports_liquid_glass() {
            let _ = settings_window.set_effects(vibrancy.then(crate::platform::settings_effects));
        }
    }
    if let Some(preview_window) = app.get_webview_window("preview") {
        let _ = preview_window.set_theme(window_theme);
    }

    // Preview and HUD are floating panels over native glass/vibrancy. Liquid
    // Glass follows the window appearance set above; for the pre-26 fallback,
    // HudWindow is a dark-only material, so light theme uses Popover instead
    // (it left the light preview sitting on a dark gray backdrop).
    #[cfg(target_os = "macos")]
    for label in ["preview", "hud"] {
        use tauri::window::Effect;

        if let Some(window) = app.get_webview_window(label) {
            let _ = window.set_theme(window_theme);
            let fallback = if is_light {
                Effect::Popover
            } else {
                Effect::HudWindow
            };
            let _ = window
                .set_effects(vibrancy.then(|| crate::platform::glass_effects(fallback, label)));
        }
    }
}

/// Sync all window themes when system theme changes (called from frontend).
#[tauri::command]
pub fn sync_system_theme(app: AppHandle) {
    update_window_effects_for_theme(&app, "system");
}

/// Open a URL in the default browser.
#[tauri::command]
pub async fn open_url(url: String) -> Result<(), String> {
    let parsed = url::Url::parse(&url).map_err(|e| format!("Invalid URL: {}", e))?;
    if !matches!(
        parsed.scheme(),
        "http" | "https" | "x-apple.systempreferences"
    ) {
        return Err("Only http/https and system preferences URLs are allowed".to_string());
    }
    let normalized = parsed.as_str();

    #[cfg(target_os = "macos")]
    Command::new("open")
        .arg(normalized)
        .spawn()
        .map_err(|e| format!("Failed to open URL: {}", e))?;

    #[cfg(target_os = "windows")]
    Command::new("cmd")
        .args(["/c", "start", "", normalized])
        .spawn()
        .map_err(|e| format!("Failed to open URL: {}", e))?;

    #[cfg(target_os = "linux")]
    Command::new("xdg-open")
        .arg(normalized)
        .spawn()
        .map_err(|e| format!("Failed to open URL: {}", e))?;

    Ok(())
}

/// Get the total storage size used by the app (database, images and file copies), in bytes.
#[tauri::command]
pub async fn get_storage_size(app: AppHandle) -> Result<u64, String> {
    let app_data = app.path().app_data_dir().map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        let mut total: u64 = 0;

        // Database file + WAL/SHM
        for name in ["recopy.db", "recopy.db-wal", "recopy.db-shm"] {
            if let Ok(meta) = std::fs::metadata(app_data.join(name)) {
                total += meta.len();
            }
        }

        fn dir_size(path: &std::path::Path) -> u64 {
            let mut size = 0;
            if let Ok(entries) = std::fs::read_dir(path) {
                for entry in entries.flatten() {
                    if let Ok(ft) = entry.file_type() {
                        if ft.is_file() {
                            size += entry.metadata().map(|m| m.len()).unwrap_or(0);
                        } else if ft.is_dir() {
                            size += dir_size(&entry.path());
                        }
                    }
                }
            }
            size
        }
        for dir in ["images", clip_util::files::SNAPSHOT_ROOT] {
            total += dir_size(&app_data.join(dir));
        }

        total
    })
    .await
    .map_err(|e| e.to_string())
}

/// Set tray icon visibility at runtime (macOS only).
#[tauri::command]
pub fn set_tray_visible(app: AppHandle, visible: bool) -> Result<(), String> {
    let tray = app
        .tray_by_id("recopy_tray")
        .ok_or_else(|| "Tray icon not found".to_string())?;
    tray.set_visible(visible).map_err(|e| e.to_string())
}

#[cfg(test)]
mod note_title_tests {
    use super::normalize_note_title;

    #[test]
    fn note_title_validation_supports_unicode_and_rejects_multiline_or_oversized_names() {
        assert_eq!(
            normalize_note_title("  公司 VPN 账号  ").unwrap(),
            "公司 VPN 账号"
        );
        assert_eq!(normalize_note_title("   ").unwrap(), "");
        assert!(normalize_note_title(&"账".repeat(80)).is_ok());
        assert!(normalize_note_title(&"账".repeat(81)).is_err());
        assert!(normalize_note_title("first\nsecond").is_err());
        assert!(normalize_note_title("first\u{2028}second").is_err());
        assert!(normalize_note_title("first\0second").is_err());
    }
}

#[cfg(test)]
mod preview_size_tests {
    use super::*;

    #[test]
    fn table_preview_is_tall_enough_for_every_row() {
        let detail: ItemDetail = serde_json::from_value(serde_json::json!({
            "id": "1",
            "note_title": "",
            "content_type": "file",
            "plain_text": "",
            "content_size": 0,
            "revision": 0,
            "file": {
                "mode": "table",
                "kind": "text",
                "missing": false,
                "text": { "content": "a,b\n".repeat(9), "truncated": false, "encoding": "UTF-8" },
            },
        }))
        .unwrap();

        // 9 rows of 33, the card's padding (56) and the window's own chrome (36).
        let (_, height) = calculate_preview_size(&detail, 1600.0, 900.0);
        assert_eq!(height, 389.0);
    }
}

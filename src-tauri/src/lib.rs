mod clipboard;
mod commands;
mod db;
mod platform;

use commands::clipboard::{self as clip_cmd, CapturedClipboard};
use commands::files as file_cmd;
use db::models::ContentType;
use std::{
    collections::VecDeque,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

/// Self-initiated writes waiting for their matching clipboard change event.
/// Expiry prevents a dropped/coalesced plugin event from suppressing a later user copy.
static PENDING_INTERNAL_CLIPBOARD_WRITES: LazyLock<PendingClipboardWrites> =
    LazyLock::new(PendingClipboardWrites::default);
const INTERNAL_CLIPBOARD_WRITE_TTL: Duration = Duration::from_secs(2);
const AUTOSTART_HIDDEN_ARG: &str = "--hidden";
/// The plugin default (40 KB, KeepOne) deletes the whole log on rotation, which
/// held about a day of history. Rotate at 1 MB and keep the last few files.
const LOG_MAX_FILE_SIZE: u128 = 1_000_000;
const LOG_ROTATED_FILES_KEPT: usize = 4;

/// Binaries run straight out of Cargo's `target/` (`tauri dev`, local release
/// test builds) live next to a `Cargo.toml`; installed copies never do.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
fn is_cargo_build_output(exe: &std::path::Path) -> bool {
    exe.ancestors().any(|dir| {
        dir.file_name().is_some_and(|name| name == "target")
            && dir
                .parent()
                .is_some_and(|parent| parent.join("Cargo.toml").is_file())
    })
}

/// Only installed copies may (re)write the login item: the refresh points it at
/// the running binary, so a dev or test build would hijack the user's autostart.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
fn should_refresh_autostart() -> bool {
    !cfg!(debug_assertions)
        && std::env::current_exe()
            .map(|exe| !is_cargo_build_output(&exe))
            .unwrap_or(true)
}

fn should_show_main_window_for_second_instance(args: &[String]) -> bool {
    !args
        .iter()
        .skip(1)
        .any(|arg| arg == AUTOSTART_HIDDEN_ARG || arg == "--minimized")
}

#[derive(Default)]
struct PendingClipboardWrites {
    deadlines: Mutex<VecDeque<Instant>>,
}

impl PendingClipboardWrites {
    fn register(&self, now: Instant) {
        self.deadlines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push_back(now + INTERNAL_CLIPBOARD_WRITE_TTL);
    }

    fn cancel_one(&self) {
        self.deadlines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop_back();
    }

    fn consume(&self, now: Instant) -> bool {
        let mut deadlines = self
            .deadlines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while deadlines.front().is_some_and(|deadline| *deadline <= now) {
            deadlines.pop_front();
        }
        deadlines.pop_front().is_some()
    }
}

/// Register one expected clipboard change before a self-initiated write.
pub fn set_skip_next_clipboard_change() {
    PENDING_INTERNAL_CLIPBOARD_WRITES.register(Instant::now());
}

/// Remove one expected clipboard change when a self-initiated write fails.
pub fn clear_skip_next_clipboard_change() {
    PENDING_INTERNAL_CLIPBOARD_WRITES.cancel_one();
}

fn cached_setting(app: &tauri::AppHandle, key: &str, default: &str) -> String {
    app.try_state::<db::SettingsCache>()
        .and_then(|cache| cache.get(key))
        .unwrap_or_else(|| default.to_string())
}

/// Whether the windows show native material: not when the user turned it off, here or for
/// the whole system. Call on the main thread.
pub fn vibrancy_enabled(app: &tauri::AppHandle) -> bool {
    cached_setting(app, "vibrancy", "true") != "false" && !platform::reduces_transparency()
}

fn cached_setting_bool(app: &tauri::AppHandle, key: &str, default: bool) -> bool {
    match app
        .try_state::<db::SettingsCache>()
        .and_then(|cache| cache.get(key))
    {
        Some(value) => value == "true",
        None => default,
    }
}
use tauri::{
    Emitter, Listener, Manager,
    menu::{MenuBuilder, MenuItemBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_x::init())
        .plugin(
            tauri_plugin_log::Builder::default()
                .level(log::LevelFilter::Info)
                .max_file_size(LOG_MAX_FILE_SIZE)
                .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepSome(
                    LOG_ROTATED_FILES_KEPT,
                ))
                .build(),
        )
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![AUTOSTART_HIDDEN_ARG]),
        ))
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if should_show_main_window_for_second_instance(&args) {
                show_main_window(app);
            }
        }))
        .plugin(tauri_plugin_os::init());

    // Register updater + process plugins (gated behind self-update feature for App Store compat)
    #[cfg(feature = "self-update")]
    let builder = builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init());

    builder
        .invoke_handler(tauri::generate_handler![
            clip_cmd::get_clipboard_items,
            clip_cmd::get_clipboard_item,
            clip_cmd::search_clipboard_items,
            file_cmd::get_thumbnail,
            file_cmd::get_preview_picture,
            file_cmd::get_file_status,
            file_cmd::open_file_item,
            file_cmd::reveal_file_item,
            clip_cmd::get_item_detail,
            clip_cmd::delete_clipboard_item,
            clip_cmd::paste_clipboard_item,
            clip_cmd::paste_as_plain_text,
            clip_cmd::paste_thumbnail,
            clip_cmd::copy_text_to_clipboard,
            clip_cmd::toggle_favorite,
            clip_cmd::set_note_title,
            clip_cmd::get_favorited_items,
            clip_cmd::get_settings,
            clip_cmd::get_setting,
            clip_cmd::set_setting,
            clip_cmd::clear_history,
            clip_cmd::run_retention_cleanup,
            clip_cmd::unregister_shortcut,
            clip_cmd::register_shortcut,
            clip_cmd::open_url,
            clip_cmd::show_context_menu,
            clip_cmd::open_settings_window,
            clip_cmd::show_preview_window,
            clip_cmd::hide_preview_window,
            clip_cmd::animate_close_preview,
            clip_cmd::get_current_preview,
            clip_cmd::hide_window,
            clip_cmd::quit_app,
            clip_cmd::show_copy_hud,
            clip_cmd::get_storage_size,
            clip_cmd::set_tray_visible,
            clip_cmd::sync_system_theme,
        ])
        .setup(|app| {
            // Hide dock icon (tao overrides LSUIElement at startup, so must set programmatically)
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            // Initialize database
            let app_handle = app.handle().clone();
            tauri::async_runtime::block_on(async {
                db::init(&app_handle)
                    .await
                    .expect("Failed to initialize database");
            });

            // Windows autostart self-healing: re-register on every launch if DB says enabled.
            // Compensates for known upstream issue (plugins-workspace#771) where the registry
            // entry is silently deleted after the first boot.
            #[cfg(target_os = "windows")]
            {
                if let Some(pool) = app.handle().try_state::<db::DbPool>() {
                    let auto_start = tauri::async_runtime::block_on(async {
                        db::queries::get_setting(&pool.0, "auto_start")
                            .await
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| "false".to_string())
                    });
                    if auto_start == "true" && !should_refresh_autostart() {
                        log::info!("Autostart self-healing skipped for a development build");
                    } else if auto_start == "true" {
                        use tauri_plugin_autostart::ManagerExt;
                        match app.autolaunch().enable() {
                            Ok(_) => log::info!("Autostart self-healing: registry re-registered"),
                            Err(e) => log::warn!("Autostart self-healing failed: {}", e),
                        }
                    }
                }
            }

            // macOS autostart healing: refresh existing LaunchAgent so it carries
            // AUTOSTART_HIDDEN_ARG. Without the marker, a launchd re-run can hit
            // single-instance and make the hidden panel flash.
            #[cfg(target_os = "macos")]
            {
                if let Some(pool) = app.handle().try_state::<db::DbPool>() {
                    let auto_start = tauri::async_runtime::block_on(async {
                        db::queries::get_setting(&pool.0, "auto_start")
                            .await
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| "false".to_string())
                    });
                    if auto_start == "true" && !should_refresh_autostart() {
                        log::info!("Autostart LaunchAgent refresh skipped for a development build");
                    } else if auto_start == "true" {
                        use tauri_plugin_autostart::ManagerExt;
                        match app.autolaunch().enable() {
                            Ok(_) => log::info!("Autostart LaunchAgent refreshed"),
                            Err(e) => log::warn!("Autostart LaunchAgent refresh failed: {}", e),
                        }
                    }
                }
            }

            // Initialize preview state for Quick Look feature
            app.manage(db::models::PreviewState::default());
            app.manage(db::models::PreviewClosing(
                std::sync::atomic::AtomicBool::new(false),
            ));

            // Initialize NSPanel store (must be before init_platform which stores panels)
            #[cfg(target_os = "macos")]
            app.manage(platform::nspanel::PanelStore::new());

            // Initialize platform (convert window to NSPanel on macOS)
            platform::init_platform(app)?;

            // Initialize HUD panel (non-activating copy feedback)
            if let Err(e) = platform::init_hud_panel(app) {
                log::warn!("Failed to init HUD panel: {}", e);
            }

            // Initialize preview panel (non-activating Quick Look)
            if let Err(e) = platform::init_preview_panel(app) {
                log::warn!("Failed to init preview panel: {}", e);
            }

            // Apply theme materials now rather than during the first panel open.
            let theme = cached_setting(app.handle(), "theme", "system");
            clip_cmd::update_window_effects_for_theme(app.handle(), &theme);

            // Setup system tray
            setup_tray(app)?;

            // Register global shortcut
            setup_global_shortcut(app.handle())?;

            // Setup focus-loss hiding for main window
            setup_blur_hide(app.handle());

            // Finish startup file cleanup before capture can save new image files.
            let app_handle_ret = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Ok(data) = app_handle_ret.path().app_data_dir() {
                    match tauri::async_runtime::spawn_blocking(move || {
                        clipboard::storage::cleanup_staging(&data.join("capture-staging"))
                    })
                    .await
                    {
                        Ok(Ok(_)) => {}
                        result => log::warn!("Startup staging cleanup failed: {:?}", result),
                    }
                }
                commands::clipboard::cleanup_orphan_files(&app_handle_ret).await;
                async {
                    let pool = match app_handle_ret.try_state::<db::DbPool>() {
                        Some(p) => p,
                        None => return,
                    };
                    let policy = db::queries::get_setting(&pool.0, "retention_policy")
                        .await
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| "unlimited".to_string());

                    if policy == "unlimited" {
                        return;
                    }

                    let days = db::queries::get_setting(&pool.0, "retention_days")
                        .await
                        .ok()
                        .flatten()
                        .and_then(|v| v.parse::<i64>().ok())
                        .unwrap_or(30);
                    let count = db::queries::get_setting(&pool.0, "retention_count")
                        .await
                        .ok()
                        .flatten()
                        .and_then(|v| v.parse::<i64>().ok())
                        .unwrap_or(1000);

                    // Read before the rows that name them are gone
                    let owned = db::queries::get_retention_overflow_owned_paths(
                        &pool.0, &policy, days, count,
                    )
                    .await
                    .unwrap_or_default();

                    match db::queries::cleanup_by_retention(&pool.0, &policy, days, count).await {
                        Ok(deleted) if deleted > 0 => {
                            log::info!("Startup retention cleanup: removed {} items", deleted);
                            let _ = app_handle_ret.emit("clipboard-changed", serde_json::json!({}));
                            clip_cmd::remove_abandoned_paths(&pool.0, owned).await;
                        }
                        Err(e) => log::warn!("Startup retention cleanup failed: {}", e),
                        _ => {}
                    }
                }
                .await;
                start_clipboard_monitor(app_handle_ret.clone());

                // After the monitor: a large history must not delay capturing.
                maintain_storage(&app_handle_ret).await;
            });

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[derive(Debug, PartialEq)]
struct MainWindowLayout {
    win_w: f64,
    win_h: f64,
    x: f64,
    y: f64,
    min_w: f64,
    min_h: f64,
    max_w: f64,
    max_h: f64,
    resizable: bool,
}

#[derive(Debug, Copy, Clone, PartialEq)]
struct TargetMonitor {
    physical_x: i32,
    physical_y: i32,
    physical_w: u32,
    physical_h: u32,
    scale_factor: f64,
}

#[derive(Debug, PartialEq)]
struct MainWindowPlacement {
    layout: MainWindowLayout,
    physical_x: i32,
    physical_y: i32,
    physical_w: u32,
    physical_h: u32,
    physical_min_w: u32,
    physical_min_h: u32,
    physical_max_w: u32,
    physical_max_h: u32,
}

struct MainWindowLayoutArgs<'a> {
    panel_position: &'a str,
    flat_mode_tb: &'a str,
    mon_x: f64,
    mon_y: f64,
    screen_w: f64,
    screen_h: f64,
    menu_bar_height: f64,
    is_windows: bool,
}

struct MainWindowPlacementArgs<'a> {
    panel_position: &'a str,
    flat_mode_tb: &'a str,
    target_monitor: TargetMonitor,
    menu_bar_height: f64,
    is_windows: bool,
}

fn calculate_main_window_layout(args: MainWindowLayoutArgs<'_>) -> MainWindowLayout {
    let margin = 6.0_f64;
    let horizontal_margin = if args.is_windows && matches!(args.panel_position, "bottom" | "top") {
        0.0
    } else {
        margin
    };
    let vertical_top_inset = if args.is_windows {
        0.0
    } else if args.menu_bar_height > 0.0 {
        args.menu_bar_height + 3.0
    } else {
        38.0
    };
    let vertical_bottom_margin = if args.is_windows { 0.0 } else { margin };
    let vertical_edge_margin = if args.is_windows { 0.0 } else { margin };

    match args.panel_position {
        "top" => {
            let win_w = args.screen_w - horizontal_margin * 2.0;
            let win_h = if args.flat_mode_tb == "true" {
                366.0
            } else {
                420.0
            };
            MainWindowLayout {
                win_w,
                win_h,
                x: args.mon_x + horizontal_margin,
                y: args.mon_y,
                min_w: win_w,
                min_h: 300.0,
                max_w: win_w,
                max_h: 800.0,
                resizable: true,
            }
        }
        "left" => {
            let win_w = 380.0;
            let win_h = args.screen_h - vertical_top_inset - vertical_bottom_margin;
            MainWindowLayout {
                win_w,
                win_h,
                x: args.mon_x + vertical_edge_margin,
                y: args.mon_y + vertical_top_inset,
                min_w: win_w,
                min_h: win_h,
                max_w: win_w,
                max_h: win_h,
                resizable: false,
            }
        }
        "right" => {
            let win_w = 380.0;
            let win_h = args.screen_h - vertical_top_inset - vertical_bottom_margin;
            MainWindowLayout {
                win_w,
                win_h,
                x: args.mon_x + args.screen_w - win_w - vertical_edge_margin,
                y: args.mon_y + vertical_top_inset,
                min_w: win_w,
                min_h: win_h,
                max_w: win_w,
                max_h: win_h,
                resizable: false,
            }
        }
        _ => {
            let win_w = args.screen_w - horizontal_margin * 2.0;
            let win_h = if args.flat_mode_tb == "true" {
                366.0
            } else {
                380.0
            };
            MainWindowLayout {
                win_w,
                win_h,
                x: args.mon_x + horizontal_margin,
                y: args.mon_y + args.screen_h - win_h - margin,
                min_w: win_w,
                min_h: 300.0,
                max_w: win_w,
                max_h: 800.0,
                resizable: true,
            }
        }
    }
}

fn logical_px_to_physical(value: f64, scale_factor: f64) -> u32 {
    (value * scale_factor).round().max(1.0) as u32
}

fn calculate_main_window_placement(args: MainWindowPlacementArgs<'_>) -> MainWindowPlacement {
    let scale_factor = if args.target_monitor.scale_factor > 0.0 {
        args.target_monitor.scale_factor
    } else {
        1.0
    };
    let logical_mon_x = args.target_monitor.physical_x as f64 / scale_factor;
    let logical_mon_y = args.target_monitor.physical_y as f64 / scale_factor;
    let layout = calculate_main_window_layout(MainWindowLayoutArgs {
        panel_position: args.panel_position,
        flat_mode_tb: args.flat_mode_tb,
        mon_x: logical_mon_x,
        mon_y: logical_mon_y,
        screen_w: args.target_monitor.physical_w as f64 / scale_factor,
        screen_h: args.target_monitor.physical_h as f64 / scale_factor,
        menu_bar_height: args.menu_bar_height,
        is_windows: args.is_windows,
    });

    let physical_x =
        args.target_monitor.physical_x + ((layout.x - logical_mon_x) * scale_factor).round() as i32;
    let physical_y =
        args.target_monitor.physical_y + ((layout.y - logical_mon_y) * scale_factor).round() as i32;

    MainWindowPlacement {
        physical_x,
        physical_y,
        physical_w: logical_px_to_physical(layout.win_w, scale_factor),
        physical_h: logical_px_to_physical(layout.win_h, scale_factor),
        physical_min_w: logical_px_to_physical(layout.min_w, scale_factor),
        physical_min_h: logical_px_to_physical(layout.min_h, scale_factor),
        physical_max_w: logical_px_to_physical(layout.max_w, scale_factor),
        physical_max_h: logical_px_to_physical(layout.max_h, scale_factor),
        layout,
    }
}

fn target_monitor_from_tauri(monitor: tauri::Monitor) -> TargetMonitor {
    TargetMonitor {
        physical_x: monitor.position().x,
        physical_y: monitor.position().y,
        physical_w: monitor.size().width,
        physical_h: monitor.size().height,
        scale_factor: monitor.scale_factor(),
    }
}

fn target_monitor_for_main_window(
    app: &tauri::AppHandle,
    window: &tauri::WebviewWindow,
) -> Option<TargetMonitor> {
    app.cursor_position()
        .ok()
        .and_then(|cursor| app.monitor_from_point(cursor.x, cursor.y).ok().flatten())
        .or_else(|| window.current_monitor().ok().flatten())
        .map(target_monitor_from_tauri)
}

/// Show the main window: position depends on `panel_position` setting.
pub fn show_main_window(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };

    // Same default as the settings store and the settings window.
    let theme = cached_setting(app, "theme", "system");
    let language = cached_setting(app, "language", "system");
    let update_check_interval = cached_setting(app, "update_check_interval", "weekly");
    let panel_position = cached_setting(app, "panel_position", "bottom");
    let flat_mode_tb = cached_setting(app, "flat_mode_tb", "false");
    let panel_open_selection = cached_setting(app, "panel_open_selection", "preserve");
    let clear_search_after_use = cached_setting(app, "clear_search_after_use", "false");
    let search_history_enabled = cached_setting(app, "search_history_enabled", "true");
    let vibrancy = cached_setting(app, "vibrancy", "true");

    // Detect the monitor containing the cursor for multi-display setups.
    // Use physical placement from the target monitor so hidden-window stale
    // monitor scale does not affect cross-display positioning.
    if let Some(target_monitor) = target_monitor_for_main_window(app, &window) {
        let placement = calculate_main_window_placement(MainWindowPlacementArgs {
            panel_position: &panel_position,
            flat_mode_tb: &flat_mode_tb,
            target_monitor,
            menu_bar_height: platform::platform_menu_bar_height(),
            is_windows: cfg!(target_os = "windows"),
        });

        platform::platform_prepare_main_window_rect(
            &window,
            placement.physical_x,
            placement.physical_y,
            placement.physical_w,
            placement.physical_h,
        );

        let _ = window.set_size(tauri::Size::Physical(tauri::PhysicalSize::new(
            placement.physical_w,
            placement.physical_h,
        )));
        let _ = window.set_min_size(Some(tauri::Size::Physical(tauri::PhysicalSize::new(
            placement.physical_min_w,
            placement.physical_min_h,
        ))));
        let _ = window.set_max_size(Some(tauri::Size::Physical(tauri::PhysicalSize::new(
            placement.physical_max_w,
            placement.physical_max_h,
        ))));
        let _ = window.set_resizable(placement.layout.resizable);
        #[cfg(target_os = "windows")]
        if placement.layout.resizable {
            if let Some(hwnd) = window.hwnd().ok().map(|h| h.0 as isize) {
                platform::install_nchittest_hook(hwnd, &panel_position);
            }
        }
        let _ = window.set_position(tauri::Position::Physical(tauri::PhysicalPosition::new(
            placement.physical_x,
            placement.physical_y,
        )));
    }

    commands::clipboard::update_window_effects_for_theme(app, &theme);

    platform::platform_show_window(app, &panel_position);
    if let Some(pool) = app.try_state::<db::DbPool>() {
        let pool = pool.0.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = db::queries::prewarm_search(&pool).await {
                log::warn!("Search prewarm failed: {}", e);
            }
        });
    }
    let menu_bar_height = platform::platform_menu_bar_height();
    let _ = app.emit(
        "recopy-show",
        serde_json::json!({
            "theme": theme,
            "language": language,
            "update_check_interval": update_check_interval,
            "panel_position": panel_position,
            "flat_mode_tb": flat_mode_tb,
            "panel_open_selection": panel_open_selection,
            "clear_search_after_use": clear_search_after_use,
            "search_history_enabled": search_history_enabled,
            "vibrancy": vibrancy,
            "reduce_transparency": platform::reduces_transparency(),
            "menu_bar_height": menu_bar_height,
        }),
    );
}

/// Hide the main window and close preview if open.
/// Emits "recopy-hide" so the frontend can reset its visual state for the next show.
pub fn hide_main_window(app: &tauri::AppHandle) {
    let _ = app.emit("recopy-hide", ());
    platform::platform_hide_window(app);
    hide_preview(app);
}

/// Hide the preview and park its poll loop; the next show wakes it.
pub fn hide_preview(app: &tauri::AppHandle) {
    clip_cmd::next_preview_request();
    platform::platform_hide_preview(app);
    if let Some(state) = app.try_state::<db::models::PreviewState>() {
        state.close();
    }
}

/// Show the preview window with adaptive sizing (pre-created at startup).
/// Positions the preview adjacent to the main panel based on `panel_position`:
/// bottom → above, top → below, left → right of, right → left of.
pub fn show_preview_window_impl(
    app: &tauri::AppHandle,
    width: f64,
    height: f64,
    panel_position: &str,
    window_theme: Option<tauri::Theme>,
) {
    let Some(window) = app.get_webview_window("preview") else {
        return;
    };

    // Resize to match content (Tauri handles thread dispatch internally)
    let _ = window.set_size(tauri::Size::Logical(tauri::LogicalSize::new(width, height)));

    // Apply theme: None = follow system, Some = locked
    let _ = window.set_theme(window_theme);

    // Set CSS animation transform-origin to scale toward the panel edge
    let origin = match panel_position {
        "top" => "center top",
        "left" => "left center",
        "right" => "right center",
        _ => "center bottom",
    };
    let _ = window.eval(format!(
        "document.documentElement.style.setProperty('--preview-origin','{}')",
        origin
    ));

    // Position adjacent to the main panel
    let gap = 8.0;
    // Menu bar / notch safe area
    let top_inset = platform::platform_preview_top_inset();
    let positioned = (|| -> Option<()> {
        let monitor = window.current_monitor().ok()??;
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

        // Safe top boundary: below menu bar / notch
        let safe_top = mon_y + top_inset;

        let (x, y) = match panel_position {
            "top" => {
                // Below the panel, centered horizontally
                (mon_x + (screen_w - width) / 2.0, panel_y + panel_h + gap)
            }
            "left" => {
                // Right of the panel, centered vertically within safe area
                let visible_h = screen_h - top_inset;
                let cy = safe_top + (visible_h - height) / 2.0;
                (panel_x + panel_w + gap, cy.max(safe_top))
            }
            "right" => {
                // Left of the panel, centered vertically within safe area
                let visible_h = screen_h - top_inset;
                let cy = safe_top + (visible_h - height) / 2.0;
                (panel_x - width - gap, cy.max(safe_top))
            }
            _ => {
                // "bottom": above the panel, centered horizontally
                // Clamp so the top edge doesn't go above menu bar / notch
                let y = (panel_y - height - gap).max(safe_top);
                (mon_x + (screen_w - width) / 2.0, y)
            }
        };

        let _ = window.set_position(tauri::Position::Logical(tauri::LogicalPosition::new(x, y)));
        Some(())
    })();

    // Fallback: center on screen if main panel position unavailable
    if positioned.is_none() {
        let _ = window.center();
    }

    // The item detail loads asynchronously before this runs. If the panel was
    // hidden meanwhile (close-on-blur, shortcut toggle), showing now would leave
    // an orphaned, non-activated preview with no key route to close it.
    if !platform::platform_is_visible(app) {
        if let Some(state) = app.try_state::<db::models::PreviewState>() {
            state.close();
        }
        return;
    }

    // Show panel — dispatched to main thread inside platform_show_preview
    platform::platform_show_preview(app);

    // Wake the parked poll loop. Queued after the show so the page is visible.
    let _ = window.eval("window.__recopyPreviewWake?.()");
}

fn detect_language(app: &tauri::App) -> String {
    let pool = app.state::<db::DbPool>();
    // Read language setting from DB
    if let Ok(Some(lang)) =
        tauri::async_runtime::block_on(db::queries::get_setting(&pool.0, "language"))
        && (lang == "zh" || lang == "en")
    {
        return lang;
    }
    // Fallback: detect system language
    let locale = sys_locale::get_locale().unwrap_or_else(|| "en".to_string());
    if locale.starts_with("zh") {
        "zh".to_string()
    } else {
        "en".to_string()
    }
}

fn setup_tray(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let lang = detect_language(app);
    let (show_label, settings_label, quit_label) = if lang == "zh" {
        ("显示 Recopy", "设置...", "退出")
    } else {
        ("Show Recopy", "Settings...", "Quit")
    };

    let show = MenuItemBuilder::with_id("show", show_label).build(app)?;
    let settings = MenuItemBuilder::with_id("settings", settings_label).build(app)?;
    let quit = MenuItemBuilder::with_id("quit", quit_label).build(app)?;

    let menu = MenuBuilder::new(app)
        .item(&show)
        .separator()
        .item(&settings)
        .separator()
        .item(&quit)
        .build()?;

    let icon_bytes = if cfg!(target_os = "macos") {
        include_bytes!("../icons/tray-icon.png").as_slice()
    } else {
        include_bytes!("../icons/tray-icon-win.png").as_slice()
    };
    let icon = tauri::image::Image::from_bytes(icon_bytes)?;

    // Read show_tray_icon setting from DB
    let show_tray = {
        let pool = app.state::<db::DbPool>();
        tauri::async_runtime::block_on(db::queries::get_setting(&pool.0, "show_tray_icon"))
            .ok()
            .flatten()
            .unwrap_or_else(|| "true".to_string())
    };

    let tray = TrayIconBuilder::with_id("recopy_tray")
        .icon(icon)
        .icon_as_template(true)
        .tooltip("Recopy")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app: &tauri::AppHandle, event| match event.id().as_ref() {
            "show" => {
                show_main_window(app);
            }
            "settings" => {
                open_settings_window(app);
            }
            "quit" => {
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray: &tauri::tray::TrayIcon, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;

    // Apply initial visibility from settings
    if show_tray != "true" {
        let _ = tray.set_visible(false);
    }

    Ok(())
}

fn open_settings_window(app: &tauri::AppHandle) {
    let theme_str = cached_setting(app, "theme", "system");
    let window_theme = match theme_str.as_str() {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    };
    crate::open_settings_window_impl(app, window_theme);
}

/// Shared settings window creation logic.
/// `window_theme`: None = follow system, Some = locked light/dark.
/// Re-registers global shortcut on window close to guard against
/// the shortcut recorder leaving it unregistered.
pub fn open_settings_window_impl(app: &tauri::AppHandle, window_theme: Option<tauri::Theme>) {
    // Settings takes over the interaction; do not rely on a blur event to
    // dismiss the non-activating panel or its preview.
    hide_main_window(app);

    // If settings window already exists, just show it
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }

    let url = tauri::WebviewUrl::App("index.html?page=settings".into());
    // Create the window in its final theme, filled with the page's
    // --color-background, so neither the title bar nor the canvas shows the
    // wrong palette before React applies data-theme. Theme switches update it
    // in update_window_effects_for_theme().
    let is_light = match window_theme {
        Some(tauri::Theme::Light) => Some(true),
        Some(_) => Some(false),
        None => commands::clipboard::system_prefers_light(),
    };
    let builder = tauri::WebviewWindowBuilder::new(app, "settings", url)
        .title("Recopy Settings")
        .inner_size(720.0, 560.0)
        .min_inner_size(600.0, 440.0)
        .resizable(true)
        .center()
        .theme(window_theme);
    let builder = match commands::clipboard::settings_window_background(is_light) {
        Some(color) => builder.background_color(color),
        None => builder,
    };
    #[cfg(target_os = "macos")]
    let builder = if platform::supports_liquid_glass() {
        let builder = builder
            .transparent(true)
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true);
        if vibrancy_enabled(app) {
            builder.effects(platform::settings_effects())
        } else {
            builder
        }
    } else {
        builder
    };
    let window = match builder.build() {
        Ok(w) => {
            #[cfg(target_os = "macos")]
            if platform::supports_liquid_glass() {
                platform::style_settings_window(&w);
            }
            let _ = w.set_focus();
            w
        }
        Err(e) => {
            log::error!("Failed to open settings window: {}", e);
            return;
        }
    };

    let app_clone = app.clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::Destroyed = event {
            use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

            let shortcut = cached_setting(&app_clone, "shortcut", "CommandOrControl+Shift+V");
            let _ = app_clone.global_shortcut().unregister_all();
            let app_inner = app_clone.clone();
            let _ = app_clone.global_shortcut().on_shortcut(
                shortcut.as_str(),
                move |_app, _shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        if platform::platform_is_visible(&app_inner) {
                            hide_main_window(&app_inner);
                        } else {
                            show_main_window(&app_inner);
                        }
                    }
                },
            );
            log::info!("Global shortcut re-registered after settings window closed");
        }
    });
}

fn setup_global_shortcut(app: &tauri::AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;

    let shortcut = cached_setting(app, "shortcut", "CommandOrControl+Shift+V");

    let app_handle = app.clone();
    app.global_shortcut()
        .on_shortcut(shortcut.as_str(), move |_app, _shortcut, event| {
            if event.state == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                if platform::platform_is_visible(&app_handle) {
                    hide_main_window(&app_handle);
                } else {
                    show_main_window(&app_handle);
                }
            }
        })?;

    log::info!("Global shortcut registered: {}", shortcut);
    Ok(())
}

fn setup_blur_hide(app: &tauri::AppHandle) {
    // On macOS with NSPanel, focus events come via tauri://blur emitted
    // by the panel event handler (window_did_resign_key).
    // On other platforms, use the standard WindowEvent::Focused(false).
    #[cfg(target_os = "macos")]
    {
        let app_handle = app.clone();
        app.listen("tauri://blur", move |_event| {
            // Skip if the panel is not currently visible (blur from settings window etc.)
            if !platform::platform_is_visible(&app_handle) {
                return;
            }

            let app_handle = app_handle.clone();
            if cached_setting_bool(&app_handle, "close_on_blur", true) {
                hide_main_window(&app_handle);
            }
        });
    }

    #[cfg(not(target_os = "macos"))]
    {
        // Main window focus events:
        // - Focused(true):  clear preview guard (focus dance complete after show+set_focus)
        // - Focused(false): hide unless guard is active (preview opening stole focus briefly)
        if let Some(window) = app.get_webview_window("main") {
            let w = window.clone();
            window.on_window_event(move |event| match event {
                tauri::WindowEvent::Focused(true) => {
                    platform::set_preview_focus_guard(false);
                    // On Windows: user clicked Recopy → remove keyboard hook
                    // (webview now receives keyboard input directly).
                    platform::on_window_focused();
                }
                tauri::WindowEvent::Focused(false) => {
                    if platform::is_preview_focus_guard() {
                        return;
                    }
                    let app_handle = w.app_handle().clone();
                    let win = w.clone();
                    tauri::async_runtime::spawn(async move {
                        // Debounce: on Windows 11, resize and other interactions
                        // cause transient blur. Wait briefly and recheck focus.
                        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                        let main_focused = win.is_focused().unwrap_or(false);
                        let preview_focused = app_handle
                            .get_webview_window("preview")
                            .and_then(|preview| preview.is_focused().ok())
                            .unwrap_or(false);
                        if !platform::should_hide_after_recopy_focus_check(
                            main_focused,
                            preview_focused,
                        ) {
                            return;
                        }
                        if cached_setting_bool(&app_handle, "close_on_blur", true) {
                            hide_main_window(&app_handle);
                        }
                    });
                }
                _ => {}
            });
        }

        // Preview window blur (safety net): if preview somehow gets focus
        // (e.g. user clicks on it), close all when it loses focus.
        // Guard check prevents firing during the show+set_focus dance.
        if let Some(preview) = app.get_webview_window("preview") {
            let app_handle = app.clone();
            let preview_window = preview.clone();
            preview.on_window_event(move |event| {
                if let tauri::WindowEvent::Focused(false) = event {
                    if platform::is_preview_focus_guard() {
                        return;
                    }
                    if platform::take_preview_programmatic_hide() {
                        return;
                    }
                    let app_inner = app_handle.clone();
                    let preview_inner = preview_window.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                        let main_focused = app_inner
                            .get_webview_window("main")
                            .and_then(|main| main.is_focused().ok())
                            .unwrap_or(false);
                        let preview_focused = preview_inner.is_focused().unwrap_or(false);
                        if !platform::should_hide_after_recopy_focus_check(
                            main_focused,
                            preview_focused,
                        ) {
                            return;
                        }
                        if cached_setting_bool(&app_inner, "close_on_blur", true) {
                            hide_main_window(&app_inner);
                        }
                    });
                }
            });
        }

        // On Windows: mouse hook emits this when user clicks outside all Recopy
        // windows (non-activating window never fires Focused(false) on its own).
        let app_click = app.clone();
        app.listen("platform-click-outside", move |_| {
            let app_inner = app_click.clone();
            tauri::async_runtime::spawn(async move {
                if cached_setting_bool(&app_inner, "close_on_blur", true) {
                    hide_main_window(&app_inner);
                }
            });
        });
    }
}

/// Background upkeep of the database file; failures only cost speed, never data.
async fn maintain_storage(app: &tauri::AppHandle) {
    let Some(pool) = app.try_state::<db::DbPool>() else {
        return;
    };
    let classify = |name: &str| clipboard::file_kind::classify_name(name).as_str();
    match db::queries::backfill_file_kinds(&pool.0, classify).await {
        Ok(0) => {}
        Ok(filled) => {
            log::info!("Classified {} older file items", filled);
            let _ = app.emit("clipboard-changed", serde_json::json!({}));
        }
        Err(e) => log::warn!("Classifying older file items failed: {}", e),
    }
    match db::queries::move_inline_thumbnails(&pool.0).await {
        Ok(0) => {}
        Ok(moved) => log::info!("Moved {} thumbnails out of the item table", moved),
        Err(e) => log::warn!("Moving inline thumbnails failed: {}", e),
    }
    match db::queries::compact_if_fragmented(&pool.0).await {
        Ok(Some(bytes)) => log::info!("Compacted the database, released {}B", bytes),
        Ok(None) => {}
        Err(e) => log::warn!("Compacting the database failed: {}", e),
    }
}

fn start_clipboard_monitor(app: tauri::AppHandle) {
    let app_clone = app.clone();

    // Bounded channel: listener only enqueues, worker processes sequentially
    let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(32);

    // An event carries no content, so the clipboard has to be read before the next copy
    // replaces it. Reading and storing are separate workers: a slow database write (such
    // as startup compaction) then delays storing, but loses nothing in between.
    let (captured_tx, mut captured_rx) = capture_queue(CAPTURE_QUEUE_BYTES);

    let app_reader = app_clone.clone();
    tauri::async_runtime::spawn(async move {
        while rx.recv().await.is_some() {
            if let Some(captured) = capture_clipboard(&app_reader).await {
                let bytes = captured_bytes(&captured);
                captured_tx.push(captured, bytes).await;
            }
        }
    });

    // Single writer — stores clips one at a time, in the order they were copied
    let app_writer = app_clone.clone();
    tauri::async_runtime::spawn(async move {
        while let Some((captured, _memory)) = captured_rx.recv().await {
            store_captured(&app_writer, captured).await;
        }
    });

    tauri::async_runtime::spawn(async move {
        // Start the clipboard watcher via the plugin's command
        if let Err(e) = tauri_plugin_clipboard_x::start_listening(app_clone.clone()).await {
            log::error!("Failed to start clipboard listener: {}", e);
            return;
        }
        log::info!("Clipboard monitor started");

        // Listen for clipboard change events — enqueue, never spawn
        app_clone.listen(
            "plugin:clipboard-x://clipboard_changed",
            move |_event: tauri::Event| {
                // try_send: drops event if channel is full (backpressure)
                let _ = tx.try_send(());
            },
        );
    });
}

/// Memory for clips read but not stored yet; only when it is used up does reading wait.
/// Counting clips instead would make a burst of short texts wait, and lose some of them.
const CAPTURE_QUEUE_BYTES: usize = 256 * 1024 * 1024;

struct CaptureQueue<T> {
    tx: tokio::sync::mpsc::UnboundedSender<(T, tokio::sync::OwnedSemaphorePermit)>,
    memory: std::sync::Arc<tokio::sync::Semaphore>,
    max_bytes: usize,
}

/// The receiver frees a clip's memory by dropping the permit that comes with it.
fn capture_queue<T>(
    max_bytes: usize,
) -> (
    CaptureQueue<T>,
    tokio::sync::mpsc::UnboundedReceiver<(T, tokio::sync::OwnedSemaphorePermit)>,
) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let memory = std::sync::Arc::new(tokio::sync::Semaphore::new(max_bytes));
    let queue = CaptureQueue {
        tx,
        memory,
        max_bytes,
    };
    (queue, rx)
}

impl<T> CaptureQueue<T> {
    async fn push(&self, clip: T, bytes: usize) {
        // A clip larger than the whole budget waits until it is alone.
        let permits = bytes.clamp(1, self.max_bytes) as u32;
        if let Ok(permit) = self.memory.clone().acquire_many_owned(permits).await {
            let _ = self.tx.send((clip, permit));
        }
    }
}

async fn capture_clipboard(app: &tauri::AppHandle) -> Option<CapturedClipboard> {
    // Skip self-initiated clipboard writes to avoid redundant processing
    if PENDING_INTERNAL_CLIPBOARD_WRITES.consume(Instant::now()) {
        log::info!("Skipping self-initiated clipboard change");
        return None;
    }

    // Determine content type and read clipboard
    let captured = extract_clipboard_content(app).await?;
    log::info!("Clipboard changed: type={}", captured.content_type.as_str());
    Some(captured)
}

/// Everything a captured clip keeps in memory. Text is held twice: as content and as a string.
fn captured_bytes(captured: &CapturedClipboard) -> usize {
    clipboard::payload_size(&captured.content, captured.rich_content.as_deref())
        .saturating_add(captured.plain_text.len())
}

fn within_size_limit(captured: &CapturedClipboard, max_size_mb: usize) -> bool {
    // Files were limited while capturing: a reference to a large one costs nothing.
    if captured.files.is_some() {
        return true;
    }
    let bytes = clipboard::payload_size(&captured.content, captured.rich_content.as_deref());
    let fits = !clipboard::exceeds_size_limit(bytes, max_size_mb);
    if !fits {
        log::info!(
            "Clipboard content exceeds size limit ({}B > {}MB), skipping",
            bytes,
            max_size_mb
        );
    }
    fits
}

async fn store_captured(app: &tauri::AppHandle, captured: CapturedClipboard) {
    let result = clip_cmd::process_clipboard_change(app, captured).await;

    match result {
        Ok(Some(id)) => {
            let _ = app.emit("clipboard-changed", serde_json::json!({ "id": id }));
        }
        Ok(None) => {}
        Err(e) => log::error!("Failed to process clipboard: {}", e),
    }
}

async fn extract_clipboard_content(app: &tauri::AppHandle) -> Option<CapturedClipboard> {
    let max_size_mb = cached_setting(
        app,
        "max_item_size_mb",
        &clipboard::DEFAULT_MAX_ITEM_SIZE_MB.to_string(),
    )
    .parse::<usize>()
    .unwrap_or(clipboard::DEFAULT_MAX_ITEM_SIZE_MB);

    // The plugin's pasteboard probes (`has_*`, `read_files`) call AppKit without an
    // autorelease pool. On a long-lived async worker those autoreleased objects never
    // drain, so read on a blocking thread inside an explicit pool.
    let max_bytes = max_size_mb.saturating_mul(1024 * 1024);
    let reader = app.clone();
    let read = tauri::async_runtime::spawn_blocking(move || {
        platform::with_autorelease_pool(|| {
            // Try files first
            let paths = clipboard::files::read_clipboard_paths();
            let content = paths
                .is_empty()
                .then(|| read_clipboard_content(&reader, max_bytes))
                .flatten();
            (paths, content)
        })
    });
    let content = match read.await {
        Ok((paths, content)) if paths.is_empty() => content,
        // Nothing worth keeping means nothing at all: next to its path, the clipboard only
        // holds the file's name and icon.
        Ok((paths, _)) => capture_files(app, paths, max_bytes as u64).await,
        Err(error) => {
            log::warn!("Clipboard read task failed: {}", error);
            None
        }
    };
    // Checked before queueing, so an oversized clip never waits there in memory.
    content.filter(|captured| within_size_limit(captured, max_size_mb))
}

async fn capture_files(
    app: &tauri::AppHandle,
    paths: Vec<String>,
    max_bytes: u64,
) -> Option<CapturedClipboard> {
    use clipboard::files::FileCapture;
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| log::warn!("Failed to locate app data: {}", e))
        .ok()?;
    Some(
        match file_cmd::capture_files(paths, data_dir, max_bytes).await? {
            FileCapture::Image(bytes) => {
                CapturedClipboard::new(ContentType::Image, bytes, String::new())
            }
            FileCapture::Files(files) => CapturedClipboard {
                files: Some(files.clone()),
                ..CapturedClipboard::new(ContentType::File, files.identity, files.paths.join("\n"))
            },
        },
    )
}

/// Everything but files.
fn read_clipboard_content(app: &tauri::AppHandle, max_bytes: usize) -> Option<CapturedClipboard> {
    use tauri::async_runtime::block_on;

    // The plugin writes PNGs to disk. Own a per-capture directory and reclaim it
    // before dedup/storage, including oversize and producer/read failure paths.
    if let Ok(true) = block_on(tauri_plugin_clipboard_x::has_image()) {
        let captured = app
            .path()
            .app_data_dir()
            .map_err(|e| e.to_string())
            .and_then(|data_dir| {
                clipboard::storage::read_staged_image(
                    &data_dir.join("capture-staging"),
                    max_bytes,
                    |directory| {
                        block_on(tauri_plugin_clipboard_x::read_image(
                            app.clone(),
                            Some(directory.to_path_buf()),
                        ))
                        .map(|image| image.path)
                    },
                )
            });
        match captured {
            Ok(Some(bytes)) => {
                return Some(CapturedClipboard::new(
                    ContentType::Image,
                    bytes,
                    String::new(),
                ));
            }
            Ok(None) => {
                log::info!("Skipping image exceeding configured size limit");
                return None;
            }
            Err(error) => log::warn!("Failed to capture image: {}", error),
        }
    }

    // Try HTML (rich text)
    if let Ok(true) = block_on(tauri_plugin_clipboard_x::has_html())
        && let Ok(html) = block_on(tauri_plugin_clipboard_x::read_html())
    {
        let plain = block_on(tauri_plugin_clipboard_x::read_text()).unwrap_or_default();
        return Some(CapturedClipboard {
            rich_content: Some(html.into_bytes()),
            ..CapturedClipboard::new(ContentType::RichText, plain.as_bytes().to_vec(), plain)
        });
    }

    // Try text-based content: link (pure URL) or plain text
    if let Ok(true) = block_on(tauri_plugin_clipboard_x::has_text())
        && let Ok(text) = block_on(tauri_plugin_clipboard_x::read_text())
    {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            // Check if it's a pure URL
            if let Ok(parsed) = url::Url::parse(trimmed)
                && matches!(parsed.scheme(), "http" | "https")
            {
                return Some(CapturedClipboard::new(
                    ContentType::Link,
                    trimmed.as_bytes().to_vec(),
                    trimmed.to_string(),
                ));
            }
        }
        // Fall through to plain text
        if !text.is_empty() {
            return Some(CapturedClipboard::new(
                ContentType::PlainText,
                text.as_bytes().to_vec(),
                text,
            ));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_blocked_writer_does_not_stop_a_burst_of_copies_from_being_read() {
        let (queue, mut captured) = capture_queue(CAPTURE_QUEUE_BYTES);
        // Nothing is received meanwhile, as when compaction holds the write lock.
        let burst = async {
            for clip in 0..1000 {
                queue.push(clip, 1024).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), burst)
            .await
            .expect("reading must not wait for the writer");
        for clip in 0..1000 {
            assert_eq!(captured.recv().await.unwrap().0, clip);
        }
    }

    #[test]
    fn a_clip_over_the_item_limit_is_dropped_before_queueing() {
        let clip = |text: usize, rich: usize| {
            let content = vec![0; text];
            CapturedClipboard {
                rich_content: Some(vec![0; rich]),
                ..CapturedClipboard::new(ContentType::RichText, content, String::new())
            }
        };
        const MB: usize = 1024 * 1024;
        assert!(within_size_limit(&clip(MB / 2, MB / 2), 1));
        assert!(!within_size_limit(&clip(MB / 2, MB / 2 + 1), 1));
    }

    #[test]
    fn a_captured_clip_counts_every_copy_of_its_text() {
        let clip = CapturedClipboard {
            rich_content: Some(vec![0; 5]),
            ..CapturedClipboard::new(ContentType::RichText, vec![0; 10], "x".repeat(10))
        };
        assert_eq!(captured_bytes(&clip), 25);
    }

    #[tokio::test]
    async fn the_capture_queue_stays_within_its_memory_budget() {
        let (queue, mut captured) = capture_queue(100);
        queue.push("small", 60).await;
        let mut oversized = std::pin::pin!(queue.push("oversized", 500));
        let wait = Duration::from_millis(20);
        assert!(tokio::time::timeout(wait, &mut oversized).await.is_err());

        drop(captured.recv().await);
        oversized.await;
        assert_eq!(captured.recv().await.unwrap().0, "oversized");
    }

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn cargo_build_output_is_detected_but_installed_copies_are_not() {
        let root = std::env::temp_dir().join(format!("recopy-autostart-{}", std::process::id()));
        let crate_dir = root.join("repo/src-tauri");
        std::fs::create_dir_all(crate_dir.join("target/release")).unwrap();
        std::fs::write(crate_dir.join("Cargo.toml"), "").unwrap();
        // A `target` folder that is not Cargo's (no sibling Cargo.toml).
        std::fs::create_dir_all(root.join("apps/target/bin")).unwrap();

        assert!(is_cargo_build_output(
            &crate_dir.join("target/release/recopy")
        ));
        assert!(is_cargo_build_output(
            &crate_dir.join("target/debug/recopy")
        ));
        assert!(!is_cargo_build_output(&root.join("apps/target/bin/recopy")));
        assert!(!is_cargo_build_output(std::path::Path::new(
            "/Applications/Recopy.app/Contents/MacOS/recopy"
        )));
        assert!(!is_cargo_build_output(std::path::Path::new(
            r"C:\Program Files\Recopy\recopy.exe"
        )));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn second_instance_hidden_autostart_should_not_show_main_window() {
        assert!(!should_show_main_window_for_second_instance(&args(&[
            "/Applications/Recopy.app/Contents/MacOS/recopy",
            "--hidden",
        ])));
    }

    #[test]
    fn second_instance_minimized_autostart_should_not_show_main_window() {
        assert!(!should_show_main_window_for_second_instance(&args(&[
            "/Applications/Recopy.app/Contents/MacOS/recopy",
            "--minimized",
        ])));
    }

    #[test]
    fn second_instance_user_launch_should_show_main_window() {
        assert!(should_show_main_window_for_second_instance(&args(&[
            "/Applications/Recopy.app/Contents/MacOS/recopy",
        ])));
    }

    #[test]
    fn pending_internal_clipboard_writes_are_consumed_individually() {
        let now = std::time::Instant::now();
        let pending = PendingClipboardWrites::default();

        pending.register(now);
        pending.register(now);

        assert!(pending.consume(now));
        assert!(pending.consume(now));
        assert!(!pending.consume(now));
    }

    #[test]
    fn failed_internal_clipboard_write_removes_only_one_pending_slot() {
        let now = std::time::Instant::now();
        let pending = PendingClipboardWrites::default();

        pending.register(now);
        pending.register(now);
        pending.cancel_one();

        assert!(pending.consume(now));
        assert!(!pending.consume(now));
    }

    #[test]
    fn expired_internal_clipboard_write_does_not_suppress_future_event() {
        let now = std::time::Instant::now();
        let pending = PendingClipboardWrites::default();

        pending.register(now);

        assert!(!pending.consume(now + INTERNAL_CLIPBOARD_WRITE_TTL));
    }

    #[test]
    fn windows_bottom_layout_uses_full_monitor_width() {
        let layout = calculate_main_window_layout(MainWindowLayoutArgs {
            panel_position: "bottom",
            flat_mode_tb: "false",
            mon_x: 0.0,
            mon_y: 0.0,
            screen_w: 1280.0,
            screen_h: 720.0,
            menu_bar_height: 0.0,
            is_windows: true,
        });

        assert_eq!(layout.win_w, 1280.0);
        assert_eq!(layout.x, 0.0);
        assert_eq!(layout.y, 720.0 - 380.0 - 6.0);
    }

    #[test]
    fn non_windows_bottom_layout_keeps_horizontal_margin() {
        let layout = calculate_main_window_layout(MainWindowLayoutArgs {
            panel_position: "bottom",
            flat_mode_tb: "false",
            mon_x: 0.0,
            mon_y: 0.0,
            screen_w: 1280.0,
            screen_h: 720.0,
            menu_bar_height: 0.0,
            is_windows: false,
        });

        assert_eq!(layout.win_w, 1268.0);
        assert_eq!(layout.x, 6.0);
    }

    #[test]
    fn windows_left_layout_uses_full_monitor_height() {
        let layout = calculate_main_window_layout(MainWindowLayoutArgs {
            panel_position: "left",
            flat_mode_tb: "false",
            mon_x: 0.0,
            mon_y: 0.0,
            screen_w: 1280.0,
            screen_h: 720.0,
            menu_bar_height: 0.0,
            is_windows: true,
        });

        assert_eq!(layout.x, 0.0);
        assert_eq!(layout.y, 0.0);
        assert_eq!(layout.win_h, 720.0);
        assert_eq!(layout.min_h, 720.0);
        assert_eq!(layout.max_h, 720.0);
    }

    #[test]
    fn windows_right_layout_uses_full_monitor_height() {
        let layout = calculate_main_window_layout(MainWindowLayoutArgs {
            panel_position: "right",
            flat_mode_tb: "false",
            mon_x: 0.0,
            mon_y: 0.0,
            screen_w: 1280.0,
            screen_h: 720.0,
            menu_bar_height: 0.0,
            is_windows: true,
        });

        assert_eq!(layout.y, 0.0);
        assert_eq!(layout.win_h, 720.0);
        assert_eq!(layout.x, 1280.0 - 380.0);
    }

    #[test]
    fn non_windows_left_layout_keeps_menu_bar_top_inset() {
        let layout = calculate_main_window_layout(MainWindowLayoutArgs {
            panel_position: "left",
            flat_mode_tb: "false",
            mon_x: 0.0,
            mon_y: 0.0,
            screen_w: 1280.0,
            screen_h: 720.0,
            menu_bar_height: 24.0,
            is_windows: false,
        });

        assert_eq!(layout.y, 27.0);
        assert_eq!(layout.win_h, 720.0 - 27.0 - 6.0);
    }

    #[test]
    fn mixed_dpi_target_monitor_placement_uses_target_physical_bounds() {
        let placement = calculate_main_window_placement(MainWindowPlacementArgs {
            panel_position: "bottom",
            flat_mode_tb: "false",
            target_monitor: TargetMonitor {
                physical_x: 1920,
                physical_y: 0,
                physical_w: 2560,
                physical_h: 1440,
                scale_factor: 1.5,
            },
            menu_bar_height: 0.0,
            is_windows: true,
        });

        assert_eq!(placement.physical_x, 1920);
        assert_eq!(placement.physical_w, 2560);
        assert_eq!(placement.physical_h, 570);
        assert_eq!(placement.physical_y, 1440 - 570 - 9);
    }

    #[test]
    fn non_windows_target_monitor_placement_preserves_logical_margin_in_physical_space() {
        let placement = calculate_main_window_placement(MainWindowPlacementArgs {
            panel_position: "right",
            flat_mode_tb: "false",
            target_monitor: TargetMonitor {
                physical_x: -2048,
                physical_y: 0,
                physical_w: 2048,
                physical_h: 1280,
                scale_factor: 2.0,
            },
            menu_bar_height: 24.0,
            is_windows: false,
        });

        assert_eq!(placement.physical_w, 760);
        assert_eq!(placement.physical_h, 1280 - 54 - 12);
        assert_eq!(placement.physical_x, -760 - 12);
        assert_eq!(placement.physical_y, 54);
    }
}

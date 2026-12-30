# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Commands

```bash
# Development
pnpm tauri dev              # Start full Tauri dev (Vite + Rust, hot-reload)

# Frontend tests (Vitest + jsdom)
npx vitest run              # Run once
npx vitest                  # Watch mode

# Rust tests
cd src-tauri && cargo test  # All backend tests

# Type checking
npx tsc --noEmit            # TypeScript check only

# Build
pnpm tauri build            # Production build (DMG on macOS, NSIS on Windows)
```

## Architecture

Tauri v2 **cross-platform** desktop app: **React 19 frontend** communicating with **Rust backend** via IPC commands. Targets **macOS** and **Windows** — all features must consider both platforms (keyboard shortcuts, platform APIs, window behavior, etc.).

### Frontend → Backend Communication

- Frontend calls Rust via `invoke("command_name", { args })` from `@tauri-apps/api/core`
- Rust emits events to frontend via `app.emit("event-name", payload)` — frontend listens with `listen()`
- Key events: `"clipboard-changed"` (triggers UI refresh), `"recopy-show"` (panel visibility)

### Backend (src-tauri/src/)

| Module | Purpose |
|--------|---------|
| `lib.rs` | App setup: plugin registration, tray menu (i18n), window management, global shortcut, clipboard monitor, blur-to-hide |
| `commands/clipboard.rs` | All Tauri IPC commands: CRUD, paste, favorites, settings, shortcut register/unregister, HUD |
| `commands/files.rs` | File items: thumbnails, preview data, source status, open / reveal |
| `db/` | SQLite via SQLx — `models.rs` (types), `queries.rs` (SQL), `mod.rs` (pool init + migrations) |
| `clipboard/mod.rs` | Utilities: SHA-256 hashing, thumbnail generation (400px, async for files), original image storage |
| `clipboard/file_kind.rs` | The only place that decides what type a file is (name → system → bytes); stored as `file_kind` |
| `clipboard/files.rs` | File capture: temporary files within the size limit are copied to `app_data/files/`, everything else is a path reference |
| `clipboard/preview.rs`, `text.rs` | What the preview window shows for a file; text encoding detection |
| `platform/files/` | System file types, thumbnails, open and reveal per platform (Quick Look Thumbnailing / Shell) |
| `platform/macos.rs` | NSPanel integration — floating non-activating panel, HUD panel, main-thread dispatch for AppKit |
| `platform/context_menu.rs` | Native `NSMenu` for the clipboard card context menu |
| `platform/fallback.rs` | Stubs for non-macOS platforms |

### Frontend (src/)

| Module | Purpose |
|--------|---------|
| `App.tsx` | Router: main panel / settings (`?page=settings`) / HUD (`?page=hud`) / preview (`?page=preview`). Panel animation state machine |
| `stores/` | Zustand stores — `clipboard-store` (items, search, filters), `settings-store` (theme, language, shortcut, retention, panel_position), `toast-store`, `update-store` |
| `components/` | UI: ClipboardList, ClipboardCard, SearchBar, TypeFilter, ViewTabs, TextCard/ImageCard/FileCard/RichTextCard/LinkCard, ItemContextMenu, SettingsPage, PreviewPage, CopyHud, UpdateBanner. `components/preview/` holds one view per file preview mode |
| `hooks/useKeyboardNav.ts` | Arrow keys (group-aware ↑↓), Enter (paste), Cmd+C (copy), Cmd+F (search), Cmd+, (settings), Escape (hide) |
| `hooks/useThumbnail.ts` | Lazy-load thumbnails on demand from backend |
| `hooks/useFileStatus.ts` | Asks the backend whether an item's source files still exist |
| `lib/paste.ts` | `pasteItem()` / `copyToClipboard()` — invokes Rust paste commands, shows a toast and resolves to `false` on failure |
| `i18n/` | react-i18next config + locale JSONs (zh, en) |

### Windows

| Window | Size | Behavior |
|--------|------|----------|
| Main panel | Configurable position: bottom/top (full-width × 380px), left/right (380px × full-height) | NSPanel, non-activating, always-on-top, blur-to-hide (configurable), resizable in top/bottom modes |
| Settings | 720×560 (min 600×440), centered | Resizable. Re-registers global shortcut on close |
| Preview | Sized to its content, adjacent to main panel | Non-activating NSPanel, Quick Look for clipboard items |
| HUD | 140×140, centered | Non-activating NSPanel, 800ms auto-hide, copy feedback |

### Paste Flow (critical path)

1. User presses Enter → `pasteItem(item)` → `invoke("paste_clipboard_item")`
2. Rust writes content to system clipboard (text/image/file/rich_text)
3. `platform_resign_before_paste()` — **sync** main-thread dispatch (NSPanel resigns key window)
4. `simulate_paste()` — osascript Cmd+V with 50ms delay
5. `platform_hide_window()` — **async** main-thread dispatch (avoids deadlock from blur handler)

### NSPanel (macOS)

The main window is converted to NSPanel for non-activating floating behavior. **All AppKit operations must run on the main thread** — Tauri commands execute on tokio worker threads, so `app.run_on_main_thread()` is required. `platform_resign_before_paste` uses `sync_channel` for synchronous waiting; `platform_hide_window` is fire-and-forget to avoid deadlock when called from the blur event handler (which already runs on main thread).

### Data Model

```
ClipboardItem: id (UUID), content_type (plain_text|rich_text|image|file|link),
  plain_text, rich_content?, thumbnail? (binary), image_path? (original file),
  file_path?, file_name?, source_app, source_app_name,
  content_size, content_hash (SHA-256), is_favorited, created_at, updated_at,
  file_kind, file_paths? (JSON, several files), snapshot_dir? (kept copies), pixel_hash? (images)
```

- Images: original saved to `app_data/images/YYYY-MM/{uuid}.png`, thumbnail (400px) stored as blob in DB
- File thumbnails: generated async in background, avoids blocking clipboard processing
- Files copied together form one item. Files, folders and app bundles are stored as path references
- Temporary files: a lone picture becomes an image item, others are copied to `app_data/files/` and removed with their item. Above the size limit (all of them together) they stay path references
- Dedup: SHA-256 hash check before insert (images also by pixels) — duplicates bump `updated_at` instead
- Size limit: configurable max_item_size_mb (default 10MB) applies to what Recopy stores itself, not to referenced files

### Settings System

Persisted to SQLite `settings` table. Frontend manages via `settings-store.ts`, backend via `get_setting`/`set_setting` commands.

| Setting | Key | Default | Notes |
|---------|-----|---------|-------|
| Theme | `theme` | `system` | dark / light / system |
| Language | `language` | `system` | en / zh / system |
| Global shortcut | `shortcut` | `CommandOrControl+Shift+V` | Configurable via recorder UI |
| Auto-start | `auto_start` | `false` | macOS LaunchAgent via tauri-plugin-autostart |
| Close on blur | `close_on_blur` | `true` | Panel hides when losing focus |
| Retention policy | `retention_policy` | `unlimited` | unlimited / days / count |
| Retention days | `retention_days` | `30` | When policy = days |
| Retention count | `retention_count` | `1000` | When policy = count |
| Max item size | `max_item_size_mb` | `10` | 1–100 MB |
| Update check | `update_check_interval` | `weekly` | startup / daily / weekly / monthly / never |
| Panel position | `panel_position` | `bottom` | bottom / top / left / right |

### Theme System

- Tailwind CSS v4 with `@theme` custom properties in `src/index.css`
- `html[data-theme="light"|"dark"]` controls active palette
- Persisted to DB `settings` table, default follows system `prefers-color-scheme`

### Liquid Glass (macOS 26+)

- Active when `NSGlassEffectView` exists: Rust `supports_liquid_glass()`, frontend `html[data-glass="on"]` (`src/lib/glass.ts`). Windows and macOS 15 and below keep the classic look
- Glass values live in the `html[data-glass="on"]` token blocks of `src/index.css`; component exceptions use the `glass:` variant. Use the role radii (`rounded-control/item/card/popover`) for shapes
- One sheet of native glass per window, dimmed by `--color-scrim` on `.window-surface`. Content on it uses fills, never another glass layer
- Window radii exist twice, in `window_radius()` (platform/macos.rs) and `--radius-panel/preview/hud`; a test compares them
- The card context menu is a native `NSMenu` on macOS (`platform/context_menu.rs`) and Radix elsewhere; add new actions to both lists in `ItemContextMenu.tsx`

### i18n

- react-i18next: `src/i18n/index.ts`, locales at `src/i18n/locales/{zh,en}.json`
- System language detection + manual override, persisted to DB
- Tray menu: `detect_language()` in `lib.rs` reads DB setting with `sys-locale` fallback

## Key Conventions

- **Tailwind v4**: Uses `@theme` directive for tokens, `dark:` variant tied to `data-theme` attribute (not `class="dark"`)
- **State**: Zustand stores — no Redux, no React Query. Direct `invoke()` calls for data fetching
- **UI primitives**: Radix UI (dialog, tabs, popover, context-menu) + Lucide icons
- **UI style**: Glassmorphism — `bg-white/10`, `bg-card/60`, `border-border/50`, `backdrop-blur`
- **Rust errors**: Commands return `Result<T, String>` — errors serialized as strings to frontend
- **Database**: SQLx with runtime query checking, SQLite WAL mode, async pool (max 5 connections)
- **Platform code**: Gated with `#[cfg(target_os = "macos")]` and separate `platform/` modules
- **Virtual scrolling**: `@tanstack/react-virtual` for clipboard list performance
- **IME support**: SearchBar handles `compositionstart`/`compositionend` to avoid triggering search during Chinese input

## CI

GitHub Actions on push to main + PRs:
- Frontend: `tsc --noEmit` + `vitest run`
- Rust: `cargo test` + `cargo check` per target
- Build matrix: macOS (aarch64) + Windows (x64)
- Release: version tags trigger DMG + NSIS bundle creation

## Pull Requests

- Before creating or editing a pull request body, read `.github/PULL_REQUEST_TEMPLATE.md` and follow its structure when the template exists.
- Do not replace the template with an ad hoc summary/checklist format.
- When editing an existing PR body, preserve bot-managed sections verbatim, especially CodeRabbit blocks between their start/end HTML comments.

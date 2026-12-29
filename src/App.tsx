import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { Settings } from "lucide-react";
import { platform } from "@tauri-apps/plugin-os";
import { BrandLogo } from "./components/BrandLogo";
import { DevBadge } from "./components/DevBadge";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "./components/ui/button";
import { CopyHudView } from "./components/CopyHud";
import { NoteEditor } from "./components/NoteEditor";
import { Toast } from "./components/Toast";
import { SearchBar } from "./components/SearchBar";
import { TypeFilter } from "./components/TypeFilter";
import { ViewTabs } from "./components/ViewTabs";
import { ClipboardList } from "./components/ClipboardList";
import { SettingsPage } from "./components/SettingsPage";
import { UpdateBanner } from "./components/UpdateBanner";
import { useClipboardStore } from "./stores/clipboard-store";
import { useSettingsStore, type ShowEventPayload } from "./stores/settings-store";
import { useUpdateStore } from "./stores/update-store";
import { useKeyboardNav } from "./hooks/useKeyboardNav";
import { forgetThumbnails } from "./hooks/useThumbnail";
import { getMainPanelClassName, getMainWindowShellClassName } from "./lib/panel-style";

// Expose update store to devtools console for UI testing
if (import.meta.env.DEV) {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  (window as any).__updateStore = useUpdateStore;
}
import { PreviewPage } from "./components/PreviewPage";

// Detect page type from URL params
const pageParam = new URLSearchParams(window.location.search).get("page");
const isSettingsPage = pageParam === "settings";
const isHudPage = pageParam === "hud";
const isPreviewPage = pageParam === "preview";

// Interval setting value → milliseconds
// Note: JS timers use 32-bit signed int, max safe delay is 2^31-1 (≈24.8 days).
// Values exceeding this overflow to ~1ms, causing rapid polling.
const MAX_SAFE_INTERVAL = 2_147_483_647;
const CHECK_INTERVALS: Record<string, number> = {
  daily: 24 * 60 * 60 * 1000,
  weekly: 7 * 24 * 60 * 60 * 1000,
  monthly: Math.min(30 * 24 * 60 * 60 * 1000, MAX_SAFE_INTERVAL),
};

function MainApp() {
  const refreshOnChange = useClipboardStore((s) => s.refreshOnChange);
  const applyChange = useClipboardStore((s) => s.applyChange);
  const markDirty = useClipboardStore((s) => s.markDirty);
  const onPanelShow = useClipboardStore((s) => s.onPanelShow);
  const loadSettings = useSettingsStore((s) => s.loadSettings);
  const syncSettingsFromEvent = useSettingsStore((s) => s.syncSettingsFromEvent);
  const settingsLoaded = useSettingsStore((s) => s.loaded);
  const updateCheckInterval = useSettingsStore((s) => s.settings.update_check_interval);
  const checkForUpdate = useUpdateStore((s) => s.checkForUpdate);
  const panelRef = useRef<HTMLDivElement>(null);
  const panelVisibleRef = useRef(false);

  // Keyboard navigation
  useKeyboardNav();

  // Load settings (theme, etc.) on mount
  useEffect(() => {
    loadSettings();
  }, [loadSettings]);

  // Check for updates on startup + periodic interval (wait for settings to load first)
  useEffect(() => {
    if (!settingsLoaded) return;
    const ms = CHECK_INTERVALS[updateCheckInterval];
    if (!ms) return; // "never" → no check at all
    checkForUpdate();
    const timer = setInterval(checkForUpdate, ms);
    return () => clearInterval(timer);
  }, [settingsLoaded, checkForUpdate, updateCheckInterval]);

  // Listen for clipboard change events from Rust backend. A single item is merged even
  // while the panel is hidden, so the next open has nothing left to load.
  useEffect(() => {
    const unlisten = listen<{ id?: string; redrawn?: boolean }>(
      "clipboard-changed",
      async (event) => {
        const reload = () => (panelVisibleRef.current ? refreshOnChange() : markDirty());
        const id = event.payload?.id;
        if (id && event.payload.redrawn) forgetThumbnails(id);
        if (id) await applyChange(id, reload);
        else await reload();
      },
    );
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [applyChange, markDirty, refreshOnChange]);

  // Dismiss context menus on blur (always needed regardless of close_on_blur setting).
  // Use window-scoped listener so other windows (settings) don't trigger this.
  useEffect(() => {
    const currentWindow = getCurrentWebviewWindow();
    const unlisten = currentWindow.listen("tauri://blur", () => {
      // Instantly hide any open context menu portals to prevent flash on re-show,
      // then trigger Radix's proper dismiss flow. visibility:hidden keeps animations
      // running so Radix can detect animationend and unmount the Portal cleanly.
      document.querySelectorAll<HTMLElement>('[data-slot="context-menu-content"]').forEach((el) => {
        el.style.visibility = "hidden";
      });
      document.body.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  // Reset panel visual state when the backend decides to hide the window.
  // This is driven by the "recopy-hide" event from Rust (emitted by hide_main_window),
  // NOT by blur — so close_on_blur=false correctly keeps content visible.
  useEffect(() => {
    const unlisten = listen("recopy-hide", () => {
      panelVisibleRef.current = false;
      const el = panelRef.current;
      if (el) {
        el.classList.remove("panel-enter");
        el.classList.add("panel-idle");
      }
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  // Listen for show event to replay entrance animation and refresh data.
  // Payload carries settings (theme, language, panel_position) read by Rust from DB.
  // Refresh runs in the background so IPC/DB work never delays the window reveal.
  useEffect(() => {
    const unlisten = listen<ShowEventPayload>("recopy-show", (event) => {
      panelVisibleRef.current = true;
      syncSettingsFromEvent(event.payload);
      const panelOpenSelection =
        event.payload.panel_open_selection ??
        useSettingsStore.getState().settings.panel_open_selection;
      void onPanelShow(panelOpenSelection);

      // Wait for React re-render + useLayoutEffect (scroll) to complete before animating.
      // requestAnimationFrame fires after layout/paint, ensuring scroll has settled.
      requestAnimationFrame(() => {
        const el = panelRef.current;
        if (el) {
          // Set animation direction based on panel position
          const offsets: Record<string, string> = {
            bottom: "translateY(16px)",
            top: "translateY(-16px)",
            left: "translateX(-16px)",
            right: "translateX(16px)",
          };
          const pos = event.payload.panel_position ?? "bottom";
          el.style.setProperty("--panel-offset", offsets[pos] ?? offsets.bottom);

          el.classList.remove("panel-idle");
          el.classList.add("panel-enter");
        }
      });
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [onPanelShow, syncSettingsFromEvent]);

  const panelPosition = useSettingsStore((s) => s.settings.panel_position);
  const menuBarHeight = useSettingsStore((s) => s.menuBarHeight);
  const isVertical = panelPosition === "left" || panelPosition === "right";
  const isTop = panelPosition === "top";
  const isMac = platform() === "macos";

  return (
    <div className={getMainWindowShellClassName(isMac)}>
      <div ref={panelRef} className={getMainPanelClassName({ isMac, isTop, isVertical })}>
        {/* Drag handle — visual indicator for resize edge (hidden in left/right mode) */}
        {!isVertical && (
          <div className="shrink-0 flex justify-center pointer-events-none select-none">
            <div className="w-10 h-1 bg-muted-foreground/30 rounded-full mt-0.5 mb-0" />
          </div>
        )}

        {/* Header */}
        {isVertical ? (
          <div className="shrink-0 px-3 pt-2 pb-1 space-y-1.5">
            <div className="flex items-center gap-1.5">
              <BrandLogo />
              <DevBadge />
              <span className="translate-y-px">
                <UpdateBanner />
              </span>
              <div className="flex-1" />
              <ViewTabs />
              <Button
                variant="ghost"
                size="icon-sm"
                onClick={() => invoke("open_settings_window")}
                className="ml-1 text-chrome hover:text-chrome-strong hover:bg-overlay"
              >
                <Settings size={16} />
              </Button>
            </div>
            <SearchBar />
            <TypeFilter iconOnly />
          </div>
        ) : (
          <div className="relative flex items-center justify-center gap-3 px-4 pt-3 pb-2 shrink-0">
            <div className="absolute left-4 flex items-center gap-2">
              <BrandLogo />
              <DevBadge />
              <span className="translate-y-px">
                <UpdateBanner />
              </span>
            </div>
            <ViewTabs />
            <SearchBar />
            <TypeFilter />
            <Button
              variant="ghost"
              size="icon-sm"
              onClick={() => invoke("open_settings_window")}
              className="absolute right-4 text-chrome hover:text-chrome-strong hover:bg-overlay"
            >
              <Settings size={16} />
            </Button>
          </div>
        )}

        {/* Content */}
        <div
          className="flex-1 min-h-0 pb-1"
          style={isTop && menuBarHeight > 0 ? { paddingTop: menuBarHeight } : undefined}
        >
          <ClipboardList />
        </div>
      </div>
      <Toast />
      <NoteEditor />
    </div>
  );
}

function SettingsApp() {
  const loadSettings = useSettingsStore((s) => s.loadSettings);

  useEffect(() => {
    loadSettings();
  }, [loadSettings]);

  return <SettingsPage />;
}

function HudApp() {
  const loadSettings = useSettingsStore((s) => s.loadSettings);
  const isMac = platform() === "macos";
  const [playKey, setPlayKey] = useState(0);
  const [leaving, setLeaving] = useState(false);

  useEffect(() => {
    loadSettings();
  }, [loadSettings]);

  // Driven by the backend via webview.eval (show_copy_hud / platform_fade_out_hud).
  useEffect(() => {
    window.__recopyHudShow = () => {
      setLeaving(false);
      setPlayKey((key) => key + 1);
      // Theme/vibrancy may have changed while this long-lived window was hidden.
      void useSettingsStore.getState().loadSettings();
    };
    window.__recopyHudHide = () => setLeaving(true);
    return () => {
      delete window.__recopyHudShow;
      delete window.__recopyHudHide;
    };
  }, []);

  return <CopyHudView isMac={isMac} playKey={playKey} leaving={leaving} />;
}

function App() {
  if (isPreviewPage) return <PreviewPage />;
  if (isHudPage) return <HudApp />;
  if (isSettingsPage) return <SettingsApp />;
  return <MainApp />;
}

export default App;

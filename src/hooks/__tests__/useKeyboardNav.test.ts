import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { renderHook } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import type { ClipboardItem } from "../../lib/types";

// Must mock matchMedia before importing stores (module-level code uses it)
Object.defineProperty(window, "matchMedia", {
  writable: true,
  value: vi.fn().mockImplementation((query: string) => ({
    matches: query === "(prefers-color-scheme: dark)",
    media: query,
    onchange: null,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    dispatchEvent: vi.fn(),
    addListener: vi.fn(),
    removeListener: vi.fn(),
  })),
});

vi.mock("../../lib/paste", () => ({
  pasteItem: vi.fn(),
  copyToClipboard: vi.fn(() => Promise.resolve(true)),
  copyTextToClipboard: vi.fn(() => Promise.resolve()),
}));

// Import stores AFTER matchMedia is mocked
const { useClipboardStore } = await import("../../stores/clipboard-store");
const { useSettingsStore } = await import("../../stores/settings-store");
const { useCopyHud } = await import("../../stores/copy-hud-store");
const { useKeyboardNav, previewState } = await import("../useKeyboardNav");
const { pasteItem, copyTextToClipboard, copyToClipboard } = await import("../../lib/paste");
const {
  PREVIEW_SELECTION_CHANGED_EVENT,
  PREVIEW_SELECTION_CLEAR_EVENT,
  PREVIEW_SELECTION_READY_EVENT,
} = await import("../../lib/preview-selection");

const mockedInvoke = vi.mocked(invoke);
const mockedEmit = vi.mocked(emit);
const mockedListen = vi.mocked(listen);
const mockedPasteItem = vi.mocked(pasteItem);
const mockedCopyTextToClipboard = vi.mocked(copyTextToClipboard);
const mockedCopyToClipboard = vi.mocked(copyToClipboard);
const tauriEventHandlers = new Map<string, (event: { payload: unknown }) => void>();

const mockItem = (overrides: Partial<ClipboardItem> = {}): ClipboardItem => ({
  id: "test-id-1",
  content_type: "plain_text",
  plain_text: "Hello World",
  source_app: "com.test",
  source_app_name: "TestApp",
  content_size: 11,
  content_hash: "abc123",
  is_favorited: false,
  created_at: "2026-02-23 10:00:00",
  updated_at: "2026-02-23 10:00:00",
  ...overrides,
});

function fireKey(key: string, opts: Partial<KeyboardEventInit> = {}, target?: HTMLElement) {
  const event = new KeyboardEvent("keydown", {
    key,
    bubbles: true,
    ...opts,
  });
  (target ?? document).dispatchEvent(event);
}

function fireKeyUp(key: string, opts: Partial<KeyboardEventInit> = {}, target?: HTMLElement) {
  const event = new KeyboardEvent("keyup", {
    key,
    bubbles: true,
    ...opts,
  });
  (target ?? document).dispatchEvent(event);
}

function setupItems(items: ClipboardItem[], selectedIndex = 0) {
  useClipboardStore.setState({ items, selectedIndex });
}

function setupSettings(overrides: Partial<{ panel_position: string; flat_mode_tb: string }> = {}) {
  useSettingsStore.setState({
    settings: {
      ...useSettingsStore.getState().settings,
      panel_position: overrides.panel_position ?? "bottom",
      flat_mode_tb: overrides.flat_mode_tb ?? "false",
    },
  });
}

function emitTauriEvent<T>(eventName: string, payload: T) {
  tauriEventHandlers.get(eventName)?.({ payload });
}

function acknowledgePreviewSelection(itemId: string, sequence = 1, generation = 1) {
  emitTauriEvent(PREVIEW_SELECTION_CHANGED_EVENT, { itemId, text: "", sequence, generation });
}

describe("useKeyboardNav", () => {
  let hookResult: ReturnType<typeof renderHook>;

  beforeEach(() => {
    vi.clearAllMocks();
    tauriEventHandlers.clear();
    mockedListen.mockImplementation(((
      eventName: string,
      handler: (event: { payload: unknown }) => void,
    ) => {
      tauriEventHandlers.set(eventName, handler);
      return Promise.resolve(() => {
        tauriEventHandlers.delete(eventName);
      });
    }) as typeof listen);
    useClipboardStore.setState({
      items: [],
      loading: false,
      searchQuery: "",
      filterType: "all",
      viewMode: "history",
      selectedIndex: 0,
      hasMore: true,
      isFetchingMore: false,
    } as never);
    setupSettings();
    previewState.open = false;
    hookResult = renderHook(() => useKeyboardNav());
  });

  afterEach(() => {
    hookResult.unmount();
  });

  describe("IME composition", () => {
    it("should skip all handlers when isComposing is true", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" })];
      setupItems(items, 0);
      hookResult.rerender();

      fireKey("ArrowRight", { isComposing: true });

      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });

    it("should skip all handlers when keyCode is 229", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" })];
      setupItems(items, 0);
      hookResult.rerender();

      const event = new KeyboardEvent("keydown", {
        key: "ArrowRight",
        keyCode: 229,
        bubbles: true,
      });
      document.dispatchEvent(event);

      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });
  });

  describe("Tab key", () => {
    it("should switch from history to pins and prevent default on Tab", () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ viewMode: "history" });
      hookResult.rerender();

      const event = new KeyboardEvent("keydown", {
        key: "Tab",
        bubbles: true,
        cancelable: true,
      });
      document.dispatchEvent(event);

      expect(event.defaultPrevented).toBe(true);
      expect(useClipboardStore.getState().viewMode).toBe("pins");
      expect(mockedInvoke).toHaveBeenCalledWith("get_favorited_items", {
        contentType: undefined,
        limit: 500,
        offset: 0,
      });
    });

    it("should switch from pins to history on Tab", () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ viewMode: "pins" });
      hookResult.rerender();

      fireKey("Tab");

      expect(useClipboardStore.getState().viewMode).toBe("history");
      expect(mockedInvoke).toHaveBeenCalledWith("get_clipboard_items", {
        contentType: undefined,
        limit: 500,
        offset: 0,
      });
    });

    it("should reset selection when switching views with Tab", () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ viewMode: "history", selectedIndex: 3 });
      hookResult.rerender();

      fireKey("Tab");

      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });
  });

  describe("notice with a button", () => {
    let button: HTMLButtonElement;

    beforeEach(() => {
      button = document.createElement("button");
      button.dataset.toastAction = "";
      document.body.append(button);
      setupItems([mockItem()]);
      hookResult.rerender();
    });

    afterEach(() => button.remove());

    it("should move focus to the button on Tab, then leave Enter and Space to it", () => {
      fireKey("Tab");
      expect(document.activeElement).toBe(button);
      expect(useClipboardStore.getState().viewMode).toBe("history");

      for (const key of ["Enter", " "]) {
        const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
        button.dispatchEvent(event);
        expect(event.defaultPrevented).toBe(false);
      }
      expect(pasteItem).not.toHaveBeenCalled();
      expect(mockedInvoke).not.toHaveBeenCalled();
    });

    it.each(["Tab", "ArrowRight"])("should give Enter back to the panel after %s", (key) => {
      mockedInvoke.mockResolvedValue([]);
      fireKey("Tab");
      fireKey(key, {}, button);
      expect(document.activeElement).not.toBe(button);
    });

    it("should still paste on Enter while the button is not focused", () => {
      fireKey("Enter");
      expect(pasteItem).toHaveBeenCalledTimes(1);
    });
  });

  describe("Cmd/Ctrl+Bracket — cycle type filter", () => {
    it("should cycle to the next type filter on Cmd+]", () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ filterType: "all", viewMode: "history", searchQuery: "" });
      hookResult.rerender();

      const event = new KeyboardEvent("keydown", {
        key: "]",
        metaKey: true,
        bubbles: true,
        cancelable: true,
      });
      document.dispatchEvent(event);

      expect(event.defaultPrevented).toBe(true);
      expect(useClipboardStore.getState().filterType).toBe("plain_text");
      expect(mockedInvoke).toHaveBeenCalledWith("get_clipboard_items", {
        contentType: "plain_text",
        limit: 500,
        offset: 0,
      });
    });

    it("should cycle to the previous type filter on Cmd+[", () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ filterType: "all", viewMode: "history", searchQuery: "" });
      hookResult.rerender();

      const event = new KeyboardEvent("keydown", {
        key: "[",
        metaKey: true,
        bubbles: true,
        cancelable: true,
      });
      document.dispatchEvent(event);

      expect(event.defaultPrevented).toBe(true);
      expect(useClipboardStore.getState().filterType).toBe("rich_text");
      expect(mockedInvoke).toHaveBeenCalledWith("get_clipboard_items", {
        contentType: "rich_text",
        limit: 500,
        offset: 0,
      });
    });
  });

  describe("Cmd+F / Ctrl+F — focus search", () => {
    it("should focus search input on Cmd+F", () => {
      const input = document.createElement("input");
      input.type = "text";
      document.body.appendChild(input);
      const focusSpy = vi.spyOn(input, "focus");

      fireKey("f", { metaKey: true });

      expect(focusSpy).toHaveBeenCalled();
      document.body.removeChild(input);
    });

    it("should focus search input on Ctrl+F", () => {
      const input = document.createElement("input");
      input.type = "text";
      document.body.appendChild(input);
      const focusSpy = vi.spyOn(input, "focus");

      fireKey("f", { ctrlKey: true });

      expect(focusSpy).toHaveBeenCalled();
      document.body.removeChild(input);
    });
  });

  describe("Cmd+, / Ctrl+, — open settings", () => {
    it("should invoke open_settings_window on Cmd+,", () => {
      fireKey(",", { metaKey: true });

      expect(mockedInvoke).toHaveBeenCalledWith("open_settings_window");
    });

    it("should invoke open_settings_window on Ctrl+,", () => {
      fireKey(",", { ctrlKey: true });

      expect(mockedInvoke).toHaveBeenCalledWith("open_settings_window");
    });
  });

  describe("Cmd+ArrowUp — go to top", () => {
    it("should select first item on Cmd+ArrowUp", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" }), mockItem({ id: "test-id-3" })];
      setupItems(items, 2);
      hookResult.rerender();

      fireKey("ArrowUp", { metaKey: true });

      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });
  });

  describe("Cmd+ArrowLeft — go to group start (T/B mode)", () => {
    it("should select first item of current group in bottom grouped mode", () => {
      const items = [
        mockItem({ id: "a", updated_at: new Date().toISOString().replace("T", " ").slice(0, 19) }),
        mockItem({ id: "b", updated_at: new Date().toISOString().replace("T", " ").slice(0, 19) }),
        mockItem({ id: "c", updated_at: "2020-01-01 10:00:00" }),
      ];
      setupItems(items, 1);
      setupSettings({ panel_position: "bottom", flat_mode_tb: "false" });
      hookResult.rerender();

      fireKey("ArrowLeft", { metaKey: true });

      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });

    it("should select first item in flat mode", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" })];
      setupItems(items, 1);
      setupSettings({ panel_position: "bottom", flat_mode_tb: "true" });
      hookResult.rerender();

      fireKey("ArrowLeft", { metaKey: true });

      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });

    it("should not activate in vertical (L/R) mode", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" })];
      setupItems(items, 1);
      setupSettings({ panel_position: "left" });
      hookResult.rerender();

      fireKey("ArrowLeft", { metaKey: true });

      expect(useClipboardStore.getState().selectedIndex).toBe(1);
    });
  });

  describe("modifier-held state", () => {
    it("should set modifierHeld on Meta keydown and clear it on keyup", () => {
      fireKey("Meta", { metaKey: true });
      expect((useClipboardStore.getState() as Record<string, unknown>).modifierHeld).toBe(true);

      fireKeyUp("Meta");
      expect((useClipboardStore.getState() as Record<string, unknown>).modifierHeld).toBe(false);
    });

    it("should reset modifierHeld on window blur", () => {
      useClipboardStore.setState({ modifierHeld: true } as never);

      window.dispatchEvent(new Event("blur"));

      expect((useClipboardStore.getState() as Record<string, unknown>).modifierHeld).toBe(false);
    });
  });

  describe("input focused behavior", () => {
    let input: HTMLInputElement;

    beforeEach(() => {
      input = document.createElement("input");
      input.type = "text";
      document.body.appendChild(input);
      input.focus();
    });

    afterEach(() => {
      document.body.removeChild(input);
    });

    it("should blur input on Escape when input focused", () => {
      const blurSpy = vi.spyOn(input, "blur");

      fireKey("Escape", {}, input);

      expect(blurSpy).toHaveBeenCalled();
    });

    it("should blur input on ArrowDown in bottom mode", () => {
      setupSettings({ panel_position: "bottom" });
      hookResult.rerender();
      const blurSpy = vi.spyOn(input, "blur");

      fireKey("ArrowDown", {}, input);

      expect(blurSpy).toHaveBeenCalled();
    });

    it("should not blur input on ArrowDown in top mode", () => {
      setupSettings({ panel_position: "top" });
      hookResult.rerender();
      const blurSpy = vi.spyOn(input, "blur");

      fireKey("ArrowDown", {}, input);

      expect(blurSpy).not.toHaveBeenCalled();
    });

    it("should blur input on ArrowUp in top mode", () => {
      setupSettings({ panel_position: "top" });
      hookResult.rerender();
      const blurSpy = vi.spyOn(input, "blur");

      fireKey("ArrowUp", {}, input);

      expect(blurSpy).toHaveBeenCalled();
    });

    it("should paste selected item on Enter when input focused", () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();

      fireKey("Enter", {}, input);

      expect(mockedPasteItem).toHaveBeenCalledWith(items[0]);
    });

    it("should not paste on Enter when no items exist", () => {
      setupItems([], 0);
      hookResult.rerender();

      fireKey("Enter", {}, input);

      expect(mockedPasteItem).not.toHaveBeenCalled();
    });

    it("should not handle other keys when input focused", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" })];
      setupItems(items, 0);
      hookResult.rerender();

      fireKey("ArrowRight", {}, input);

      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });

    it("should switch views on Tab without moving focus when input focused", () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ viewMode: "history" });
      hookResult.rerender();

      const event = new KeyboardEvent("keydown", {
        key: "Tab",
        bubbles: true,
        cancelable: true,
      });
      input.dispatchEvent(event);

      expect(event.defaultPrevented).toBe(true);
      expect(useClipboardStore.getState().viewMode).toBe("pins");
      expect(document.activeElement).toBe(input);
    });
  });

  describe("Space — preview toggle", () => {
    it("should open preview on Space when preview is closed", () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();

      fireKey(" ");

      expect(mockedInvoke).toHaveBeenCalledWith("show_preview_window", { id: "test-id-1" });
      expect(previewState.open).toBe(true);
    });

    it("should close preview on Space when preview is open", () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();

      // Open preview first
      fireKey(" ");
      vi.clearAllMocks();

      // Now close it
      fireKey(" ");

      expect(mockedInvoke).toHaveBeenCalledWith("animate_close_preview");
      expect(previewState.open).toBe(false);
    });

    it("should ignore key repeat on Space", () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();

      const event = new KeyboardEvent("keydown", {
        key: " ",
        bubbles: true,
        repeat: true,
      });
      document.dispatchEvent(event);

      expect(mockedInvoke).not.toHaveBeenCalledWith("show_preview_window", expect.anything());
    });

    it("should not open preview when no items", () => {
      setupItems([], 0);
      hookResult.rerender();

      fireKey(" ");

      expect(mockedInvoke).not.toHaveBeenCalledWith("show_preview_window", expect.anything());
    });
  });

  describe("Escape — close preview or hide window", () => {
    it("should close preview first if preview is open", () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();

      // Open preview
      fireKey(" ");
      vi.clearAllMocks();

      fireKey("Escape");

      expect(mockedInvoke).toHaveBeenCalledWith("animate_close_preview");
      expect(mockedInvoke).not.toHaveBeenCalledWith("hide_window");
    });

    it("should hide window when preview is not open", () => {
      fireKey("Escape");

      expect(mockedInvoke).toHaveBeenCalledWith("hide_window");
    });

    it("should not hide the window when a held Escape repeats after closing preview", () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();

      fireKey(" ");
      fireKey("Escape");
      vi.clearAllMocks();

      fireKey("Escape", { repeat: true });
      fireKey("Escape", { repeat: true });

      expect(mockedInvoke).not.toHaveBeenCalled();
    });
  });

  describe("Enter — paste", () => {
    it("should paste selected item on Enter", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" })];
      setupItems(items, 1);
      hookResult.rerender();

      fireKey("Enter");

      expect(mockedPasteItem).toHaveBeenCalledWith(items[1]);
    });

    it("should not paste when no items exist", () => {
      setupItems([], 0);
      hookResult.rerender();

      fireKey("Enter");

      expect(mockedPasteItem).not.toHaveBeenCalled();
    });

    it("should not paste when preview is open", () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();

      // Open preview
      fireKey(" ");
      vi.clearAllMocks();

      fireKey("Enter");

      expect(mockedPasteItem).not.toHaveBeenCalled();
    });
  });

  describe("Delete / Backspace — delete item", () => {
    it("should delete selected item on Delete", () => {
      const items = [mockItem()];
      setupItems(items, 0);
      mockedInvoke.mockResolvedValueOnce(undefined);
      hookResult.rerender();

      fireKey("Delete");

      expect(mockedInvoke).toHaveBeenCalledWith("delete_clipboard_item", { id: "test-id-1" });
    });

    it("should delete selected item on Backspace", () => {
      const items = [mockItem({ id: "item-2" })];
      setupItems(items, 0);
      mockedInvoke.mockResolvedValueOnce(undefined);
      hookResult.rerender();

      fireKey("Backspace");

      expect(mockedInvoke).toHaveBeenCalledWith("delete_clipboard_item", { id: "item-2" });
    });

    it("should not delete when no items exist", () => {
      setupItems([], 0);
      hookResult.rerender();

      fireKey("Delete");

      expect(mockedInvoke).not.toHaveBeenCalledWith("delete_clipboard_item", expect.anything());
    });
  });

  describe("F — toggle favorite", () => {
    it("should toggle favorite for selected item in history mode and refresh the list", async () => {
      const items = [mockItem({ id: "fav-target" }), mockItem({ id: "other" })];
      setupItems(items, 0);
      useClipboardStore.setState({ viewMode: "history", searchQuery: "" });
      mockedInvoke
        .mockResolvedValueOnce(undefined) // toggle_favorite
        .mockResolvedValueOnce(items); // refresh fetch
      hookResult.rerender();

      fireKey("f");

      await vi.waitFor(() => {
        expect(mockedInvoke).toHaveBeenCalledWith("toggle_favorite", { id: "fav-target" });
      });
      await vi.waitFor(() => {
        expect(mockedInvoke).toHaveBeenCalledWith("get_clipboard_items", {
          contentType: undefined,
          limit: 500,
          offset: 0,
        });
      });
    });

    it("should also trigger on capital F (Shift/CapsLock)", async () => {
      const items = [mockItem({ id: "fav-target" })];
      setupItems(items, 0);
      useClipboardStore.setState({ viewMode: "history", searchQuery: "" });
      mockedInvoke.mockResolvedValueOnce(undefined).mockResolvedValueOnce(items);
      hookResult.rerender();

      fireKey("F", { shiftKey: true });

      await vi.waitFor(() => {
        expect(mockedInvoke).toHaveBeenCalledWith("toggle_favorite", { id: "fav-target" });
      });
    });

    it("should refresh pins after unfavoriting in pins mode", async () => {
      const before = [
        mockItem({ id: "p-1", is_favorited: true }),
        mockItem({ id: "p-2", is_favorited: true }),
      ];
      const after = [mockItem({ id: "p-2", is_favorited: true })];
      setupItems(before, 0);
      useClipboardStore.setState({ viewMode: "pins", searchQuery: "" });
      mockedInvoke
        .mockResolvedValueOnce(undefined) // toggle_favorite
        .mockResolvedValueOnce(after); // refresh fetch (favorites)
      hookResult.rerender();

      fireKey("f");

      await vi.waitFor(() => {
        expect(mockedInvoke).toHaveBeenCalledWith("toggle_favorite", { id: "p-1" });
      });
      await vi.waitFor(() => {
        expect(mockedInvoke).toHaveBeenCalledWith("get_favorited_items", {
          contentType: undefined,
          limit: 500,
          offset: 0,
        });
      });
      await vi.waitFor(() => {
        expect(useClipboardStore.getState().items).toEqual(after);
      });
    });

    it("should be a no-op when there are no items", () => {
      setupItems([], 0);
      hookResult.rerender();

      fireKey("f");

      expect(mockedInvoke).not.toHaveBeenCalledWith("toggle_favorite", expect.anything());
    });

    it("should not toggle favorite when input is focused", () => {
      const items = [mockItem({ id: "fav-target" })];
      setupItems(items, 0);
      hookResult.rerender();

      const input = document.createElement("input");
      input.type = "text";
      document.body.appendChild(input);
      input.focus();

      fireKey("f", {}, input);

      expect(mockedInvoke).not.toHaveBeenCalledWith("toggle_favorite", expect.anything());
      document.body.removeChild(input);
    });

    it("should not trigger when Cmd is held (Cmd+F focuses search)", () => {
      const items = [mockItem({ id: "fav-target" })];
      setupItems(items, 0);
      hookResult.rerender();

      fireKey("f", { metaKey: true });

      expect(mockedInvoke).not.toHaveBeenCalledWith("toggle_favorite", expect.anything());
    });
  });

  describe("ArrowRight / ArrowLeft — horizontal navigation (T/B mode)", () => {
    it("should move selection right on ArrowRight in bottom mode", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" }), mockItem({ id: "test-id-3" })];
      setupItems(items, 0);
      hookResult.rerender();

      fireKey("ArrowRight");

      expect(useClipboardStore.getState().selectedIndex).toBe(1);
    });

    it("should move selection left on ArrowLeft in bottom mode", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" }), mockItem({ id: "test-id-3" })];
      setupItems(items, 2);
      hookResult.rerender();

      fireKey("ArrowLeft");

      expect(useClipboardStore.getState().selectedIndex).toBe(1);
    });

    it("should clamp at last item on ArrowRight", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" })];
      setupItems(items, 1);
      hookResult.rerender();

      fireKey("ArrowRight");

      expect(useClipboardStore.getState().selectedIndex).toBe(1);
    });

    it("should clamp at first item on ArrowLeft", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" })];
      setupItems(items, 0);
      hookResult.rerender();

      fireKey("ArrowLeft");

      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });

    it("should not move on ArrowRight in vertical (left) mode", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" })];
      setupItems(items, 0);
      setupSettings({ panel_position: "left" });
      hookResult.rerender();

      fireKey("ArrowRight");

      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });

    it("should not move on ArrowLeft in vertical (right) mode", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" })];
      setupItems(items, 1);
      setupSettings({ panel_position: "right" });
      hookResult.rerender();

      fireKey("ArrowLeft");

      expect(useClipboardStore.getState().selectedIndex).toBe(1);
    });
  });

  describe("ArrowDown — vertical/grouped navigation", () => {
    it("should move down in vertical (left/right) mode", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" }), mockItem({ id: "test-id-3" })];
      setupItems(items, 0);
      setupSettings({ panel_position: "left" });
      hookResult.rerender();

      fireKey("ArrowDown");

      expect(useClipboardStore.getState().selectedIndex).toBe(1);
    });

    it("should clamp at last item in vertical mode", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" })];
      setupItems(items, 1);
      setupSettings({ panel_position: "right" });
      hookResult.rerender();

      fireKey("ArrowDown");

      expect(useClipboardStore.getState().selectedIndex).toBe(1);
    });

    it("should focus search on ArrowDown in top flat mode", () => {
      const input = document.createElement("input");
      input.type = "text";
      document.body.appendChild(input);
      const focusSpy = vi.spyOn(input, "focus");

      const items = [mockItem()];
      setupItems(items, 0);
      setupSettings({ panel_position: "top", flat_mode_tb: "true" });
      hookResult.rerender();

      fireKey("ArrowDown");

      expect(focusSpy).toHaveBeenCalled();
      document.body.removeChild(input);
    });

    it("should not focus search on ArrowDown in bottom flat mode", () => {
      const input = document.createElement("input");
      input.type = "text";
      document.body.appendChild(input);
      const focusSpy = vi.spyOn(input, "focus");

      const items = [mockItem()];
      setupItems(items, 0);
      setupSettings({ panel_position: "bottom", flat_mode_tb: "true" });
      hookResult.rerender();

      fireKey("ArrowDown");

      expect(focusSpy).not.toHaveBeenCalled();
      document.body.removeChild(input);
    });
  });

  describe("ArrowUp — vertical/grouped navigation", () => {
    it("should move up in vertical mode", () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" }), mockItem({ id: "test-id-3" })];
      setupItems(items, 2);
      setupSettings({ panel_position: "left" });
      hookResult.rerender();

      fireKey("ArrowUp");

      expect(useClipboardStore.getState().selectedIndex).toBe(1);
    });

    it("should focus search when at first item in vertical mode", () => {
      const input = document.createElement("input");
      input.type = "text";
      document.body.appendChild(input);
      const focusSpy = vi.spyOn(input, "focus");

      const items = [mockItem(), mockItem({ id: "test-id-2" })];
      setupItems(items, 0);
      setupSettings({ panel_position: "left" });
      hookResult.rerender();

      fireKey("ArrowUp");

      expect(focusSpy).toHaveBeenCalled();
      document.body.removeChild(input);
    });

    it("should focus search on ArrowUp in bottom flat mode", () => {
      const input = document.createElement("input");
      input.type = "text";
      document.body.appendChild(input);
      const focusSpy = vi.spyOn(input, "focus");

      const items = [mockItem()];
      setupItems(items, 0);
      setupSettings({ panel_position: "bottom", flat_mode_tb: "true" });
      hookResult.rerender();

      fireKey("ArrowUp");

      expect(focusSpy).toHaveBeenCalled();
      document.body.removeChild(input);
    });

    it("should not focus search on ArrowUp in top flat mode", () => {
      const input = document.createElement("input");
      input.type = "text";
      document.body.appendChild(input);
      const focusSpy = vi.spyOn(input, "focus");

      const items = [mockItem()];
      setupItems(items, 0);
      setupSettings({ panel_position: "top", flat_mode_tb: "true" });
      hookResult.rerender();

      fireKey("ArrowUp");

      expect(focusSpy).not.toHaveBeenCalled();
      document.body.removeChild(input);
    });
  });

  describe("group-aware navigation (T/B grouped mode)", () => {
    const now = new Date();
    const todayStr = now.toISOString().replace("T", " ").slice(0, 19);
    const oldStr = "2020-01-01 10:00:00";

    function setupGroupedItems() {
      const items = [
        mockItem({ id: "today-0", updated_at: todayStr }),
        mockItem({ id: "today-1", updated_at: todayStr }),
        mockItem({ id: "today-2", updated_at: todayStr }),
        mockItem({ id: "old-0", updated_at: oldStr }),
        mockItem({ id: "old-1", updated_at: oldStr }),
      ];
      setupItems(items, 0);
      setupSettings({ panel_position: "bottom", flat_mode_tb: "false" });
    }

    it("should jump to next group on ArrowDown in bottom mode", () => {
      setupGroupedItems();
      useClipboardStore.setState({ selectedIndex: 1 });
      hookResult.rerender();

      fireKey("ArrowDown");

      expect(useClipboardStore.getState().selectedIndex).toBe(4);
    });

    it("should clamp column when target group is shorter", () => {
      setupGroupedItems();
      useClipboardStore.setState({ selectedIndex: 2 });
      hookResult.rerender();

      fireKey("ArrowDown");

      expect(useClipboardStore.getState().selectedIndex).toBe(4);
    });

    it("should jump to previous group on ArrowUp in bottom mode", () => {
      setupGroupedItems();
      useClipboardStore.setState({ selectedIndex: 3 });
      hookResult.rerender();

      fireKey("ArrowUp");

      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });

    it("should focus search when ArrowUp at first group in bottom mode", () => {
      const input = document.createElement("input");
      input.type = "text";
      document.body.appendChild(input);
      const focusSpy = vi.spyOn(input, "focus");

      setupGroupedItems();
      useClipboardStore.setState({ selectedIndex: 1 });
      hookResult.rerender();

      fireKey("ArrowUp");

      expect(focusSpy).toHaveBeenCalled();
      document.body.removeChild(input);
    });

    it("should focus search on ArrowDown in top mode at first group", () => {
      setupGroupedItems();
      setupSettings({ panel_position: "top", flat_mode_tb: "false" });
      useClipboardStore.setState({ selectedIndex: 1 });
      hookResult.rerender();

      const input = document.createElement("input");
      input.type = "text";
      document.body.appendChild(input);
      const focusSpy = vi.spyOn(input, "focus");

      fireKey("ArrowDown");

      expect(focusSpy).toHaveBeenCalled();
      document.body.removeChild(input);
    });

    it("should jump to next group on ArrowUp in top mode (visually up = higher index)", () => {
      setupGroupedItems();
      setupSettings({ panel_position: "top", flat_mode_tb: "false" });
      useClipboardStore.setState({ selectedIndex: 0 });
      hookResult.rerender();

      fireKey("ArrowUp");

      expect(useClipboardStore.getState().selectedIndex).toBe(3);
    });
  });

  describe("Cmd+C / Ctrl+C — copy to clipboard", () => {
    it("responds to preview readiness with the current main-owned generation", () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();
      fireKey(" ");
      mockedEmit.mockClear();

      emitTauriEvent(PREVIEW_SELECTION_READY_EVENT, undefined);

      expect(mockedEmit).toHaveBeenCalledWith(PREVIEW_SELECTION_CLEAR_EVENT, {
        generation: 1,
      });
    });

    it("should reject a higher-sequence selection from the previous preview lifecycle", async () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();
      fireKey(" ");
      acknowledgePreviewSelection(items[0].id);
      emitTauriEvent(PREVIEW_SELECTION_CHANGED_EVENT, {
        itemId: items[0].id,
        text: "selected before close",
        sequence: 10,
        generation: 1,
      });

      fireKey(" ");
      fireKey(" ");
      emitTauriEvent(PREVIEW_SELECTION_CHANGED_EVENT, {
        itemId: items[0].id,
        text: "",
        sequence: 11,
        generation: 1,
      });
      emitTauriEvent(PREVIEW_SELECTION_CHANGED_EVENT, {
        itemId: items[0].id,
        text: "late stale selection",
        sequence: 12,
        generation: 1,
      });
      fireKey("c", { metaKey: true });

      await vi.waitFor(() => {
        expect(mockedCopyToClipboard).toHaveBeenCalledWith(items[0]);
        expect(mockedCopyTextToClipboard).not.toHaveBeenCalled();
      });
    });

    it("should ignore a late preview selection event with an older sequence", async () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();
      fireKey(" ");
      acknowledgePreviewSelection(items[0].id);
      emitTauriEvent(PREVIEW_SELECTION_CHANGED_EVENT, {
        itemId: items[0].id,
        text: "new selection",
        sequence: 20,
        generation: 1,
      });
      emitTauriEvent(PREVIEW_SELECTION_CHANGED_EVENT, {
        itemId: items[0].id,
        text: "late old selection",
        sequence: 19,
        generation: 1,
      });

      fireKey("c", { metaKey: true });

      await vi.waitFor(() => {
        expect(mockedCopyTextToClipboard).toHaveBeenCalledWith("test-id-1", "new selection");
      });
    });

    it("should request DOM selection clearing when the preview closes", () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();
      fireKey(" ");
      mockedEmit.mockClear();

      fireKey(" ");

      expect(mockedEmit).toHaveBeenCalledWith(
        PREVIEW_SELECTION_CLEAR_EVENT,
        expect.objectContaining({ generation: expect.any(Number) }),
      );
    });

    it("should copy the exact active preview selection on Cmd+C", async () => {
      const showSpy = vi.fn();
      useCopyHud.setState({ show: showSpy });
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();
      fireKey(" ");
      acknowledgePreviewSelection(items[0].id);
      emitTauriEvent(PREVIEW_SELECTION_CHANGED_EVENT, {
        itemId: items[0].id,
        text: "  selected\ntext  ",
        sequence: 2,
        generation: 1,
      });

      fireKey("c", { metaKey: true });

      await vi.waitFor(() => {
        expect(mockedCopyTextToClipboard).toHaveBeenCalledWith("test-id-1", "  selected\ntext  ");
        expect(mockedCopyToClipboard).not.toHaveBeenCalled();
        expect(showSpy).toHaveBeenCalled();
      });
    });

    it("should copy the exact active preview selection on Ctrl+C", async () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();
      fireKey(" ");
      acknowledgePreviewSelection(items[0].id);
      emitTauriEvent(PREVIEW_SELECTION_CHANGED_EVENT, {
        itemId: items[0].id,
        text: "selected",
        sequence: 2,
        generation: 1,
      });

      fireKey("c", { ctrlKey: true });

      await vi.waitFor(() => {
        expect(mockedCopyTextToClipboard).toHaveBeenCalledWith("test-id-1", "selected");
        expect(mockedCopyToClipboard).not.toHaveBeenCalled();
      });
    });

    it("should not show the HUD when exact preview selection copy fails", async () => {
      const showSpy = vi.fn();
      const consoleSpy = vi.spyOn(console, "error").mockImplementation(() => {});
      useCopyHud.setState({ show: showSpy });
      mockedCopyTextToClipboard.mockRejectedValueOnce(new Error("copy failed"));
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();
      fireKey(" ");
      acknowledgePreviewSelection(items[0].id);
      emitTauriEvent(PREVIEW_SELECTION_CHANGED_EVENT, {
        itemId: items[0].id,
        text: "selected",
        sequence: 2,
        generation: 1,
      });

      fireKey("c", { metaKey: true });

      await vi.waitFor(() => {
        expect(mockedCopyTextToClipboard).toHaveBeenCalledWith("test-id-1", "selected");
        expect(consoleSpy).toHaveBeenCalledWith(
          "Failed to copy preview selection:",
          expect.any(Error),
        );
      });
      expect(showSpy).not.toHaveBeenCalled();
      consoleSpy.mockRestore();
    });

    it.each([
      { label: "empty", itemId: "test-id-1", text: "" },
      { label: "stale", itemId: "different-item", text: "selected" },
    ])(
      "should copy the whole item when the preview selection is $label",
      async ({ itemId, text }) => {
        const items = [mockItem()];
        setupItems(items, 0);
        hookResult.rerender();
        fireKey(" ");
        acknowledgePreviewSelection(items[0].id);
        emitTauriEvent(PREVIEW_SELECTION_CHANGED_EVENT, {
          itemId,
          text,
          sequence: 2,
          generation: 1,
        });

        fireKey("c", { metaKey: true });

        await vi.waitFor(() => {
          expect(mockedCopyToClipboard).toHaveBeenCalledWith(items[0]);
          expect(mockedCopyTextToClipboard).not.toHaveBeenCalled();
        });
      },
    );

    it("should clear a preview selection after closing and reopening the preview", async () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();
      fireKey(" ");
      acknowledgePreviewSelection(items[0].id);
      emitTauriEvent(PREVIEW_SELECTION_CHANGED_EVENT, {
        itemId: items[0].id,
        text: "selected",
        sequence: 2,
        generation: 1,
      });
      fireKey(" ");
      fireKey(" ");

      fireKey("c", { metaKey: true });

      await vi.waitFor(() => {
        expect(mockedCopyToClipboard).toHaveBeenCalledWith(items[0]);
        expect(mockedCopyTextToClipboard).not.toHaveBeenCalled();
      });
    });

    it("should clear a preview selection after switching away and back", async () => {
      const items = [mockItem(), mockItem({ id: "test-id-2" })];
      setupItems(items, 0);
      hookResult.rerender();
      fireKey(" ");
      acknowledgePreviewSelection(items[0].id);
      emitTauriEvent(PREVIEW_SELECTION_CHANGED_EVENT, {
        itemId: items[0].id,
        text: "selected",
        sequence: 2,
        generation: 1,
      });

      fireKey("ArrowRight");
      hookResult.rerender();
      fireKey("ArrowLeft");
      hookResult.rerender();
      fireKey("c", { metaKey: true });

      await vi.waitFor(() => {
        expect(mockedCopyToClipboard).toHaveBeenCalledWith(items[0]);
        expect(mockedCopyTextToClipboard).not.toHaveBeenCalled();
      });
    });

    it("should copy selected item on Cmd+C", async () => {
      const showSpy = vi.fn();
      useCopyHud.setState({ show: showSpy });

      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();

      fireKey("c", { metaKey: true });

      await vi.waitFor(() => {
        expect(mockedCopyToClipboard).toHaveBeenCalledWith(items[0]);
      });
    });

    it("should copy selected item on Ctrl+C", async () => {
      const items = [mockItem({ id: "ctrl-c-item" })];
      setupItems(items, 0);
      hookResult.rerender();

      fireKey("c", { ctrlKey: true });

      await vi.waitFor(() => {
        expect(mockedCopyToClipboard).toHaveBeenCalledWith(items[0]);
      });
    });

    it("should not copy when no items exist", () => {
      setupItems([], 0);
      hookResult.rerender();

      fireKey("c", { metaKey: true });

      expect(mockedCopyToClipboard).not.toHaveBeenCalled();
    });

    it("should show HUD after successful copy", async () => {
      const showSpy = vi.fn();
      useCopyHud.setState({ show: showSpy });

      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();

      fireKey("c", { metaKey: true });

      await vi.waitFor(() => {
        expect(showSpy).toHaveBeenCalled();
      });
    });
  });

  describe("Cmd/Ctrl+1..9 — quick paste", () => {
    const now = new Date();
    const todayStr = now.toISOString().replace("T", " ").slice(0, 19);
    const oldStr = "2020-01-01 10:00:00";

    it("should paste from the selected group in grouped mode", () => {
      const items = [
        mockItem({ id: "today-0", updated_at: todayStr }),
        mockItem({ id: "today-1", updated_at: todayStr }),
        mockItem({ id: "today-2", updated_at: todayStr }),
        mockItem({ id: "old-0", updated_at: oldStr }),
        mockItem({ id: "old-1", updated_at: oldStr }),
      ];
      setupItems(items, 3);
      setupSettings({ panel_position: "bottom", flat_mode_tb: "false" });
      hookResult.rerender();

      fireKey("2", { metaKey: true });

      expect(mockedPasteItem).toHaveBeenCalledWith(items[4]);
    });

    it("should paste from the first nine items in flat mode", () => {
      const items = Array.from({ length: 10 }, (_, i) => mockItem({ id: `flat-${i}` }));
      setupItems(items, 7);
      setupSettings({ panel_position: "left", flat_mode_tb: "false" });
      hookResult.rerender();

      fireKey("3", { metaKey: true });

      expect(mockedPasteItem).toHaveBeenCalledWith(items[2]);
    });

    it("should paste the ninth visible item with Cmd+9", () => {
      const items = Array.from({ length: 10 }, (_, i) => mockItem({ id: `ninth-${i}` }));
      setupItems(items, 0);
      setupSettings({ panel_position: "left", flat_mode_tb: "false" });
      hookResult.rerender();

      fireKey("9", { metaKey: true });

      expect(mockedPasteItem).toHaveBeenCalledWith(items[8]);
    });

    it("should support Ctrl+number shortcuts", () => {
      const items = Array.from({ length: 4 }, (_, i) => mockItem({ id: `ctrl-${i}` }));
      setupItems(items, 0);
      setupSettings({ panel_position: "bottom", flat_mode_tb: "true" });
      hookResult.rerender();

      fireKey("4", { ctrlKey: true });

      expect(mockedPasteItem).toHaveBeenCalledWith(items[3]);
    });

    it("should ignore out-of-range quick paste indices", () => {
      const items = [mockItem({ id: "only-one" })];
      setupItems(items, 0);
      setupSettings({ panel_position: "bottom", flat_mode_tb: "true" });
      hookResult.rerender();

      fireKey("9", { metaKey: true });

      expect(mockedPasteItem).not.toHaveBeenCalled();
    });

    it("should handle Windows platform Ctrl keydown and keyup events", () => {
      emitTauriEvent("platform-keydown", {
        key: "Control",
        ctrlKey: true,
        shiftKey: false,
      });
      expect((useClipboardStore.getState() as Record<string, unknown>).modifierHeld).toBe(true);

      emitTauriEvent("platform-keyup", {
        key: "Control",
        ctrlKey: false,
        shiftKey: false,
      });
      expect((useClipboardStore.getState() as Record<string, unknown>).modifierHeld).toBe(false);
    });

    it("should handle Windows platform Ctrl+number quick paste events", () => {
      const items = Array.from({ length: 5 }, (_, i) => mockItem({ id: `win-${i}` }));
      setupItems(items, 0);
      setupSettings({ panel_position: "left", flat_mode_tb: "false" });
      hookResult.rerender();

      emitTauriEvent("platform-keydown", {
        key: "5",
        ctrlKey: true,
        shiftKey: false,
      });

      expect(mockedPasteItem).toHaveBeenCalledWith(items[4]);
    });

    it("should not toggle preview on repeated Windows platform Space events", () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();

      const space = { key: " ", ctrlKey: false, shiftKey: false };
      emitTauriEvent("platform-keydown", { ...space, repeat: false });
      emitTauriEvent("platform-keydown", { ...space, repeat: true });
      emitTauriEvent("platform-keydown", { ...space, repeat: true });

      expect(mockedInvoke).toHaveBeenCalledWith("show_preview_window", { id: items[0].id });
      expect(mockedInvoke).not.toHaveBeenCalledWith("animate_close_preview");
      expect(previewState.open).toBe(true);
    });
  });

  describe("edge cases", () => {
    it("should handle navigation with empty items list", () => {
      setupItems([], 0);
      hookResult.rerender();

      fireKey("ArrowRight");
      fireKey("ArrowLeft");
      fireKey("ArrowDown");
      fireKey("ArrowUp");

      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });

    it("should handle navigation with single item", () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();

      fireKey("ArrowRight");
      expect(useClipboardStore.getState().selectedIndex).toBe(0);

      fireKey("ArrowLeft");
      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });

    it("should clean up event listener on unmount", () => {
      const removeListenerSpy = vi.spyOn(document, "removeEventListener");

      hookResult.unmount();

      expect(removeListenerSpy).toHaveBeenCalledWith("keydown", expect.any(Function));
      removeListenerSpy.mockRestore();
    });

    it("should not trigger c handler without modifier key", () => {
      const items = [mockItem()];
      setupItems(items, 0);
      hookResult.rerender();

      fireKey("c");

      expect(mockedCopyToClipboard).not.toHaveBeenCalled();
    });
  });
});

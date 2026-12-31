import { useNoteEditorStore } from "../stores/note-editor-store";
import { useEffect, useCallback, useRef, useMemo } from "react";
import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { useClipboardStore } from "../stores/clipboard-store";
import { useSettingsStore } from "../stores/settings-store";
import { useCopyHud } from "../stores/copy-hud-store";
import { pasteItem, copyTextToClipboard, copyToClipboard } from "../lib/paste";
import {
  getValidPreviewSelectionText,
  PREVIEW_SELECTION_CLEAR_EVENT,
  PREVIEW_SELECTION_CHANGED_EVENT,
  PREVIEW_SELECTION_READY_EVENT,
  type PreviewSelectionClearPayload,
  type PreviewSelectionPayload,
} from "../lib/preview-selection";
import { dateGroupLabel } from "../lib/time";
import { getQuickPasteTargets } from "../lib/quick-paste";
import { FILTER_TYPES } from "../lib/types";

// Module-level preview state for cross-component access.
// Set in openPreview/closePreview, reset on recopy-hide.
export const previewState = { open: false };

export function useKeyboardNav() {
  const items = useClipboardStore((s) => s.items);
  const selectedIndex = useClipboardStore((s) => s.selectedIndex);
  const filterType = useClipboardStore((s) => s.filterType);
  const viewMode = useClipboardStore((s) => s.viewMode);
  const setSelectedIndex = useClipboardStore((s) => s.setSelectedIndex);
  const setFilterType = useClipboardStore((s) => s.setFilterType);
  const setViewMode = useClipboardStore((s) => s.setViewMode);
  const setModifierHeld = useClipboardStore((s) => s.setModifierHeld);
  const panelPosition = useSettingsStore((s) => s.settings.panel_position);
  const flatModeTB = useSettingsStore((s) => s.settings.flat_mode_tb) === "true";
  const isVertical = panelPosition === "left" || panelPosition === "right";
  const shouldGroup = !isVertical && !flatModeTB;
  const previewOpenRef = useRef(false);
  const previewSelectionRef = useRef<PreviewSelectionPayload | null>(null);
  const previewSelectionSequenceRef = useRef(0);
  const previewSelectionAcceptingRef = useRef(false);
  const previewSelectionGenerationRef = useRef(0);

  // Build group info for T/B cross-group navigation (up/down preserves column position).
  // Null when L/R mode or T/B flat mode (no grouping).
  const groupInfo = useMemo(() => {
    if (isVertical || flatModeTB) return null;
    const groups: { start: number; length: number }[] = [];
    let lastLabel = "";
    items.forEach((item, i) => {
      const label = dateGroupLabel(item.updated_at);
      if (label !== lastLabel) {
        groups.push({ start: i, length: 0 });
        lastLabel = label;
      }
      groups[groups.length - 1].length++;
    });
    return groups;
  }, [items, isVertical, flatModeTB]);

  const itemsRef = useRef(items);
  useEffect(() => {
    itemsRef.current = items;
  }, [items]);

  const quickPasteTargets = useMemo(
    () => getQuickPasteTargets(items, selectedIndex, shouldGroup),
    [items, selectedIndex, shouldGroup],
  );

  const clearPreviewSelection = useCallback(() => {
    previewSelectionRef.current = null;
    previewSelectionSequenceRef.current = 0;
    previewSelectionAcceptingRef.current = false;
    previewSelectionGenerationRef.current += 1;
    void emit(PREVIEW_SELECTION_CLEAR_EVENT, {
      generation: previewSelectionGenerationRef.current,
    } satisfies PreviewSelectionClearPayload);
  }, []);

  const openPreview = useCallback(
    (id: string) => {
      clearPreviewSelection();
      previewOpenRef.current = true;
      previewState.open = true;
      invoke("show_preview_window", { id });
    },
    [clearPreviewSelection],
  );

  const closePreview = useCallback(() => {
    clearPreviewSelection();
    previewOpenRef.current = false;
    previewState.open = false;
    invoke("animate_close_preview");
  }, [clearPreviewSelection]);

  const updatePreview = useCallback(
    (id: string) => {
      clearPreviewSelection();
      invoke("show_preview_window", { id });
    },
    [clearPreviewSelection],
  );

  const handleKeyDown = useCallback(
    (e: KeyboardEvent) => {
      // The note dialog owns Enter, Escape, Tab and editing shortcuts while open.
      if (useNoteEditorStore.getState().editing) return;
      // Skip all keyboard shortcuts during IME composition (e.g. Chinese input)
      if (e.isComposing || e.keyCode === 229) return;

      const modifierHeld = e.metaKey || e.ctrlKey;
      setModifierHeld(modifierHeld);

      const target = e.target as HTMLElement;
      const isInInput = target.tagName === "INPUT";

      // A notice with a button: Tab goes to the button, which then owns Enter and Space.
      // Any other key goes back to the panel.
      const noticeAction = document.querySelector<HTMLElement>("[data-toast-action]");
      if (noticeAction && target === noticeAction) {
        if (e.key === "Enter" || e.key === " ") return;
        noticeAction.blur();
      } else if (noticeAction && e.key === "Tab") {
        e.preventDefault();
        noticeAction.focus();
        return;
      }

      // Prevent Tab from cycling focus between UI elements
      if (e.key === "Tab") {
        e.preventDefault();
        setViewMode(viewMode === "history" ? "pins" : "history");
        return;
      }

      // Cmd+F / Ctrl+F to focus search input
      if (e.key === "f" && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        const input = document.querySelector<HTMLInputElement>('input[type="text"]');
        input?.focus();
        return;
      }

      // Cmd/Ctrl+[ or ]: cycle type filters without leaving keyboard flow
      if (modifierHeld && (e.key === "[" || e.key === "]")) {
        e.preventDefault();
        const direction = e.key === "]" ? 1 : -1;
        const currentIndex = FILTER_TYPES.indexOf(filterType);
        const nextIndex =
          currentIndex === -1
            ? 0
            : (currentIndex + direction + FILTER_TYPES.length) % FILTER_TYPES.length;
        setFilterType(FILTER_TYPES[nextIndex]);
        return;
      }

      // Cmd/Ctrl+1..9: quick paste
      if (modifierHeld && e.key >= "1" && e.key <= "9") {
        e.preventDefault();
        const targetItem = quickPasteTargets[Number(e.key) - 1]?.item;
        if (targetItem) {
          pasteItem(targetItem);
        }
        return;
      }

      // Cmd+ArrowUp: global "go to top" — select first item in all modes
      if (e.key === "ArrowUp" && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        setSelectedIndex(0);
        return;
      }

      // Cmd+ArrowLeft (T/B only): go to first item of current group (or first item in flat mode)
      if (e.key === "ArrowLeft" && (e.metaKey || e.ctrlKey) && !isVertical) {
        e.preventDefault();
        if (groupInfo) {
          const curGroupIdx = groupInfo.findIndex(
            (g) => selectedIndex >= g.start && selectedIndex < g.start + g.length,
          );
          if (curGroupIdx >= 0) {
            setSelectedIndex(groupInfo[curGroupIdx].start);
          }
        } else {
          setSelectedIndex(0);
        }
        return;
      }

      // Cmd+, to open settings
      if (e.key === "," && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        invoke("open_settings_window");
        return;
      }

      // --- Input focused: only intercept keys that exit input ---
      if (isInInput) {
        if (
          e.key === "Escape" ||
          (e.key === "ArrowDown" && panelPosition !== "top") ||
          (e.key === "ArrowUp" && panelPosition === "top")
        ) {
          e.preventDefault();
          (target as HTMLElement).blur();
          return;
        }
        if (e.key === "Enter") {
          e.preventDefault();
          if (items[selectedIndex]) {
            pasteItem(items[selectedIndex]);
          }
          return;
        }
        // All other keys (typing, Space, Left/Right cursor, ArrowUp) go to input naturally
        return;
      }

      // --- Card navigation mode (input NOT focused) ---

      // Space: toggle preview (ignore key repeat from holding down)
      if (e.key === " ") {
        e.preventDefault();
        if (e.repeat) return;
        if (previewOpenRef.current) {
          closePreview();
        } else if (items[selectedIndex]) {
          openPreview(items[selectedIndex].id);
        }
        return;
      }

      // Escape: close preview first, then hide window. A held Escape must not
      // run on from closing the preview into hiding the panel.
      if (e.key === "Escape") {
        e.preventDefault();
        if (e.repeat) return;
        if (previewOpenRef.current) {
          closePreview();
        } else {
          invoke("hide_window");
        }
        return;
      }

      // Enter: block while preview is open, otherwise paste
      if (e.key === "Enter") {
        e.preventDefault();
        if (!previewOpenRef.current && items[selectedIndex]) {
          pasteItem(items[selectedIndex]);
        }
        return;
      }

      // Delete / Backspace: delete selected item
      if (e.key === "Delete" || e.key === "Backspace") {
        e.preventDefault();
        if (items[selectedIndex]) {
          useClipboardStore.getState().deleteItem(items[selectedIndex].id);
        }
        return;
      }

      // F: toggle favorite on selected item (Cmd/Ctrl+F handled earlier for search focus)
      if ((e.key === "f" || e.key === "F") && !modifierHeld) {
        e.preventDefault();
        if (items[selectedIndex]) {
          useClipboardStore.getState().toggleFavorite(items[selectedIndex].id);
        }
        return;
      }

      switch (e.key) {
        case "ArrowRight": {
          e.preventDefault();
          if (!isVertical) {
            setSelectedIndex(Math.min(selectedIndex + 1, items.length - 1));
          }
          break;
        }
        case "ArrowLeft": {
          e.preventDefault();
          if (!isVertical) {
            setSelectedIndex(Math.max(selectedIndex - 1, 0));
          }
          break;
        }
        case "ArrowDown": {
          e.preventDefault();
          if (isVertical) {
            // Linear: move to next card
            setSelectedIndex(Math.min(selectedIndex + 1, items.length - 1));
          } else if (groupInfo) {
            // T/B grouped: jump to visually lower group, preserving column position.
            // Top mode (flex-col-reverse): visually down = previous group (lower index).
            // Bottom mode: visually down = next group (higher index).
            const isReversed = panelPosition === "top";
            const curGroupIdx = groupInfo.findIndex(
              (g) => selectedIndex >= g.start && selectedIndex < g.start + g.length,
            );
            const targetGroupIdx = isReversed ? curGroupIdx - 1 : curGroupIdx + 1;
            if (targetGroupIdx >= 0 && targetGroupIdx < groupInfo.length) {
              const columnIndex = selectedIndex - groupInfo[curGroupIdx].start;
              const targetGroup = groupInfo[targetGroupIdx];
              const targetCol = Math.min(columnIndex, targetGroup.length - 1);
              setSelectedIndex(targetGroup.start + targetCol);
            } else if (isReversed && targetGroupIdx < 0) {
              // Top mode: reached visual bottom (Today) — focus search input
              document.querySelector<HTMLInputElement>('input[type="text"]')?.focus();
            }
          } else if (panelPosition === "top") {
            // T/B flat: single row, ↓ in top mode → focus search
            document.querySelector<HTMLInputElement>('input[type="text"]')?.focus();
          }
          break;
        }
        case "ArrowUp": {
          e.preventDefault();
          if (isVertical) {
            // Linear: move to previous card, or focus search at top
            if (selectedIndex > 0) {
              setSelectedIndex(selectedIndex - 1);
            } else {
              document.querySelector<HTMLInputElement>('input[type="text"]')?.focus();
            }
          } else if (groupInfo) {
            // T/B grouped: jump to visually upper group, preserving column position.
            // Top mode: visually up = next group (higher index).
            // Bottom mode: visually up = previous group (lower index).
            const isReversed = panelPosition === "top";
            const curGroupIdx = groupInfo.findIndex(
              (g) => selectedIndex >= g.start && selectedIndex < g.start + g.length,
            );
            const targetGroupIdx = isReversed ? curGroupIdx + 1 : curGroupIdx - 1;
            if (targetGroupIdx >= 0 && targetGroupIdx < groupInfo.length) {
              const columnIndex = selectedIndex - groupInfo[curGroupIdx].start;
              const targetGroup = groupInfo[targetGroupIdx];
              const targetCol = Math.min(columnIndex, targetGroup.length - 1);
              setSelectedIndex(targetGroup.start + targetCol);
            } else if (targetGroupIdx < 0) {
              // Reached visual top — focus search input
              document.querySelector<HTMLInputElement>('input[type="text"]')?.focus();
            }
          } else if (panelPosition !== "top") {
            // T/B flat: single row, ↑ in bottom mode → focus search
            document.querySelector<HTMLInputElement>('input[type="text"]')?.focus();
          }
          break;
        }
        case "c": {
          if (e.metaKey || e.ctrlKey) {
            e.preventDefault();
            const selectedItem = items[selectedIndex];
            const selectedText = getValidPreviewSelectionText(
              previewOpenRef.current,
              selectedItem?.id,
              previewSelectionRef.current,
            );
            const copyOperation = !selectedItem
              ? null
              : selectedText !== null
                ? copyTextToClipboard(selectedItem.id, selectedText).then(() => true)
                : copyToClipboard(selectedItem);
            if (copyOperation) {
              copyOperation
                .then((copied) => {
                  if (copied) useCopyHud.getState().show();
                })
                .catch((error) => {
                  console.error("Failed to copy preview selection:", error);
                });
            }
          }
          break;
        }
      }
    },
    [
      items,
      selectedIndex,
      filterType,
      viewMode,
      setSelectedIndex,
      setFilterType,
      setViewMode,
      setModifierHeld,
      groupInfo,
      isVertical,
      panelPosition,
      quickPasteTargets,
      openPreview,
      closePreview,
    ],
  );

  const handleKeyUp = useCallback(
    (e: KeyboardEvent) => {
      setModifierHeld(e.metaKey || e.ctrlKey);
    },
    [setModifierHeld],
  );

  useEffect(() => {
    document.addEventListener("keydown", handleKeyDown);
    document.addEventListener("keyup", handleKeyUp);
    return () => {
      document.removeEventListener("keydown", handleKeyDown);
      document.removeEventListener("keyup", handleKeyUp);
    };
  }, [handleKeyDown, handleKeyUp]);

  useEffect(() => {
    const resetModifierHeld = () => setModifierHeld(false);
    window.addEventListener("blur", resetModifierHeld);
    return () => {
      window.removeEventListener("blur", resetModifierHeld);
      setModifierHeld(false);
    };
  }, [setModifierHeld]);

  useEffect(() => {
    const unlistenSelection = listen<PreviewSelectionPayload>(
      PREVIEW_SELECTION_CHANGED_EVENT,
      (event) => {
        if (
          event.payload.generation !== previewSelectionGenerationRef.current ||
          event.payload.sequence <= previewSelectionSequenceRef.current
        ) {
          return;
        }

        previewSelectionSequenceRef.current = event.payload.sequence;
        if (event.payload.text.length === 0) {
          previewSelectionRef.current = null;
          previewSelectionAcceptingRef.current = true;
        } else if (previewSelectionAcceptingRef.current) {
          previewSelectionRef.current = event.payload;
        }
      },
    );
    const unlistenReady = listen(PREVIEW_SELECTION_READY_EVENT, () => {
      previewSelectionRef.current = null;
      previewSelectionSequenceRef.current = 0;
      previewSelectionAcceptingRef.current = false;
      void emit(PREVIEW_SELECTION_CLEAR_EVENT, {
        generation: previewSelectionGenerationRef.current,
      } satisfies PreviewSelectionClearPayload);
    });
    return () => {
      unlistenSelection.then((fn) => fn());
      unlistenReady.then((fn) => fn());
      previewSelectionRef.current = null;
      previewSelectionAcceptingRef.current = false;
    };
  }, []);

  // Auto-update preview when selection or underlying item changes
  const selectedItemId = items[selectedIndex]?.id;
  useEffect(() => {
    if (previewOpenRef.current && selectedItemId) {
      updatePreview(selectedItemId);
    }
  }, [selectedItemId, updatePreview]);

  // Reset preview state when the panel actually hides (Rust emits recopy-hide).
  // Using recopy-hide instead of tauri://blur avoids false resets during the
  // Windows focus dance (preview.show + main.set_focus causes a brief blur).
  useEffect(() => {
    const unlisten = listen("recopy-hide", () => {
      clearPreviewSelection();
      previewOpenRef.current = false;
      previewState.open = false;
      setModifierHeld(false);
    });
    return () => {
      unlisten.then((fn) => fn());
      clearPreviewSelection();
      previewOpenRef.current = false;
      previewState.open = false;
      setModifierHeld(false);
    };
  }, [clearPreviewSelection, setModifierHeld]);

  // Windows non-activating mode: keyboard hook forwards navigation keys as
  // platform-keydown events. Dispatch them as synthetic KeyboardEvents so the
  // existing handleKeyDown handler processes them identically.
  useEffect(() => {
    const unlisten = listen<{ key: string; ctrlKey: boolean; shiftKey: boolean; repeat?: boolean }>(
      "platform-keydown",
      (event) => {
        document.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: event.payload.key,
            ctrlKey: event.payload.ctrlKey,
            shiftKey: event.payload.shiftKey,
            repeat: event.payload.repeat ?? false,
            bubbles: true,
          }),
        );
      },
    );
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  useEffect(() => {
    const unlisten = listen<{ key: string; ctrlKey: boolean; shiftKey: boolean }>(
      "platform-keyup",
      (event) => {
        document.dispatchEvent(
          new KeyboardEvent("keyup", {
            key: event.payload.key,
            ctrlKey: event.payload.ctrlKey,
            shiftKey: event.payload.shiftKey,
            bubbles: true,
          }),
        );
      },
    );
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);
}

import { useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { copyTextToClipboard } from "../../lib/paste";
import {
  createPreviewSelection,
  emptyPreviewSelection,
  PREVIEW_SELECTION_CHANGED_EVENT,
  PREVIEW_SELECTION_CLEAR_EVENT,
  PREVIEW_SELECTION_READY_EVENT,
  type PreviewSelectionClearPayload,
} from "../../lib/preview-selection";
import { useCopyHud } from "../../stores/copy-hud-store";

/** Semi-transparent card for text-based content — readable against glassmorphism */
export function ReadableCard({ itemId, children }: { itemId: string; children: React.ReactNode }) {
  const contentRef = useRef<HTMLDivElement>(null);
  const generationRef = useRef<number | null>(null);

  useEffect(() => {
    const getContainedSelectionText = () => {
      const container = contentRef.current;
      const selection = window.getSelection();
      const anchorNode = selection?.anchorNode;
      const focusNode = selection?.focusNode;
      const belongsToContent =
        container &&
        anchorNode &&
        focusNode &&
        container.contains(anchorNode) &&
        container.contains(focusNode);

      return belongsToContent ? selection.toString() : "";
    };

    const publishSelection = () => {
      const generation = generationRef.current;
      if (generation === null) return;
      void emit(
        PREVIEW_SELECTION_CHANGED_EVENT,
        createPreviewSelection(itemId, getContainedSelectionText(), generation),
      );
    };

    const copyWholeItem = () => invoke("paste_clipboard_item", { id: itemId, autoPaste: false });

    const handleCopy = (event: ClipboardEvent) => {
      event.preventDefault();
      const selectedText = getContainedSelectionText();
      const copyOperation =
        selectedText.length > 0 ? copyTextToClipboard(itemId, selectedText) : copyWholeItem();
      void copyOperation
        .then(() => useCopyHud.getState().show())
        .catch((error) => console.error("Failed to copy preview content:", error));
    };

    document.addEventListener("selectionchange", publishSelection);
    document.addEventListener("copy", handleCopy);
    let active = true;
    const unlistenClear = listen<PreviewSelectionClearPayload>(
      PREVIEW_SELECTION_CLEAR_EVENT,
      (event) => {
        generationRef.current = event.payload.generation;
        window.getSelection()?.removeAllRanges();
        void emit(
          PREVIEW_SELECTION_CHANGED_EVENT,
          emptyPreviewSelection(itemId, event.payload.generation),
        );
      },
    );
    void unlistenClear.then(() => {
      if (active) void emit(PREVIEW_SELECTION_READY_EVENT);
    });
    return () => {
      active = false;
      document.removeEventListener("selectionchange", publishSelection);
      document.removeEventListener("copy", handleCopy);
      unlistenClear.then((fn) => fn());
      const generation = generationRef.current;
      if (generation !== null) {
        void emit(PREVIEW_SELECTION_CHANGED_EVENT, emptyPreviewSelection(itemId, generation));
      }
    };
  }, [itemId]);

  return (
    <div className="w-full h-full p-3">
      <div
        ref={contentRef}
        className="w-full h-full overflow-y-auto rounded-xl glass:rounded-[12px] bg-preview-surface p-4 select-text cursor-text"
      >
        {children}
      </div>
    </div>
  );
}

export function PlainTextPreview({ text }: { text: string }) {
  return (
    <pre className="text-sm text-foreground whitespace-pre-wrap break-words font-mono leading-relaxed">
      {text}
    </pre>
  );
}

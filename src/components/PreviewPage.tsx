import { NoteTitle } from "./NoteTitle";
import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { convertFileSrc } from "@tauri-apps/api/core";
import { emit, emitTo, listen } from "@tauri-apps/api/event";
import { useSettingsStore } from "../stores/settings-store";
import { useCopyHud } from "../stores/copy-hud-store";
import { ImageIcon, File } from "lucide-react";
import { copyTextToClipboard } from "../lib/paste";
import {
  createPreviewSelection,
  emptyPreviewSelection,
  PREVIEW_SELECTION_CHANGED_EVENT,
  PREVIEW_SELECTION_CLEAR_EVENT,
  PREVIEW_SELECTION_READY_EVENT,
  type PreviewSelectionClearPayload,
} from "../lib/preview-selection";
import type { ItemDetail, PreviewResponse, FilePreviewData } from "../lib/types";
import { createPreviewPoller } from "../lib/preview-poller";
import { sanitizeRichTextHtml } from "../lib/rich-text";
import { useThumbnail } from "../hooks/useThumbnail";

export function PreviewPage() {
  const [detail, setDetail] = useState<ItemDetail | null>(null);
  const [loading, setLoading] = useState(true);
  const [closing, setClosing] = useState(false);
  const loadSettings = useSettingsStore((s) => s.loadSettings);
  const lastIdRef = useRef<string | null>(null);

  // Load theme settings
  useEffect(() => {
    loadSettings();
  }, [loadSettings]);

  // A click or text selection can activate the preview on Windows. Keep the
  // main panel as the owner of preview state, even when it no longer receives keys.
  useEffect(() => {
    const handleCloseKey = (event: KeyboardEvent) => {
      if (
        event.isComposing ||
        event.keyCode === 229 ||
        event.ctrlKey ||
        event.altKey ||
        event.metaKey ||
        (event.key !== " " && event.key !== "Escape")
      ) {
        return;
      }
      event.preventDefault();
      if (event.repeat) return;
      void emitTo("main", "platform-keydown", {
        key: event.key,
        ctrlKey: event.ctrlKey,
        shiftKey: event.shiftKey,
      }).catch((error) => console.error("Failed to forward preview close key:", error));
    };
    document.addEventListener("keydown", handleCloseKey);
    return () => document.removeEventListener("keydown", handleCloseKey);
  }, []);

  // Poll backend for current preview data every 100ms while the preview is shown.
  // Event-based delivery doesn't work for hidden NSPanel WebViews, so polling via
  // invoke() stays the transport; but a hidden preview parks the loop (the window
  // lives for the whole app session) and the backend wakes it right after show.
  useEffect(() => {
    // Set by the backend's close signal; a poll answered before the close began
    // must not flip the exit back to an entrance. Cleared when a show wakes us.
    let closeRequested = false;
    const poller = createPreviewPoller<PreviewResponse>({
      fetch: () =>
        invoke<PreviewResponse>("get_current_preview", {
          knownId: lastIdRef.current,
        }),
      onResponse: (resp) => {
        // Parked (hidden) counts as closed, so the next show replays the entrance
        // even when the preview was hidden without its exit animation.
        setClosing(resp.closing || resp.active === false || closeRequested);
        if (resp.detail) {
          lastIdRef.current = resp.detail.id;
          setDetail(resp.detail);
        } else if (resp.note_title != null) {
          setDetail((previous) =>
            previous && previous.note_title !== resp.note_title
              ? { ...previous, note_title: resp.note_title! }
              : previous,
          );
        }
        setLoading(false);
      },
      shouldContinue: (resp) => resp.active !== false,
    });
    const wake = () => {
      closeRequested = false;
      poller.wake();
      // Theme/vibrancy may have changed while this long-lived window was hidden.
      void useSettingsStore.getState().loadSettings();
    };
    const close = () => {
      closeRequested = true;
      setClosing(true);
    };
    const wakeWhenVisible = () => {
      if (document.visibilityState === "visible") wake();
    };
    window.__recopyPreviewWake = wake;
    window.__recopyPreviewClose = close;
    document.addEventListener("visibilitychange", wakeWhenVisible);
    window.addEventListener("focus", wake);
    poller.start();
    return () => {
      poller.stop();
      if (window.__recopyPreviewWake === wake) delete window.__recopyPreviewWake;
      if (window.__recopyPreviewClose === close) delete window.__recopyPreviewClose;
      document.removeEventListener("visibilitychange", wakeWhenVisible);
      window.removeEventListener("focus", wake);
    };
  }, []);

  if (loading || !detail) {
    return (
      <div className="h-screen w-screen flex items-center justify-center text-muted-foreground text-xs">
        {loading ? "Loading..." : "Waiting for preview data..."}
      </div>
    );
  }

  return (
    <div
      className="window-surface h-screen w-screen"
      style={{ "--window-radius": "var(--radius-preview)" } as React.CSSProperties}
    >
      <div
        className={`preview-content ${closing ? "preview-exit" : "preview-enter"} h-full w-full`}
      >
        <PreviewContent detail={detail} />
      </div>
    </div>
  );
}

function PreviewContent({ detail }: { detail: ItemDetail }) {
  return (
    <div className="flex h-full flex-col">
      {detail.note_title && (
        <div className="max-h-24 shrink-0 overflow-y-auto px-3 py-2 select-none">
          <NoteTitle title={detail.note_title} expanded />
        </div>
      )}
      <div className="min-h-0 flex-1">
        <ItemPreviewBody detail={detail} />
      </div>
    </div>
  );
}

function ItemPreviewBody({ detail }: { detail: ItemDetail }) {
  switch (detail.content_type) {
    case "plain_text":
      return (
        <ReadableCard itemId={detail.id}>
          <PlainTextPreview text={detail.plain_text} />
        </ReadableCard>
      );
    case "rich_text":
      return (
        <ReadableCard itemId={detail.id}>
          <RichTextPreview html={detail.rich_content} fallback={detail.plain_text} />
        </ReadableCard>
      );
    case "image":
      return (
        <WithTitleBar title={getTitle(detail)} size={detail.content_size}>
          <ImagePreview key={detail.id} itemId={detail.id} imagePath={detail.image_path} />
        </WithTitleBar>
      );
    case "file":
      return (
        <WithTitleBar title={getTitle(detail)} size={detail.content_size}>
          <FileContent
            itemId={detail.id}
            filePath={detail.file_path}
            fileName={detail.file_name}
            contentSize={detail.content_size}
          />
        </WithTitleBar>
      );
    case "link":
      return (
        <ReadableCard itemId={detail.id}>
          <PlainTextPreview text={detail.plain_text} />
        </ReadableCard>
      );
    default:
      return (
        <ReadableCard itemId={detail.id}>
          <PlainTextPreview text={detail.plain_text} />
        </ReadableCard>
      );
  }
}

/** Title bar + 3-side padded content — Quick Look style */
function WithTitleBar({
  title,
  size,
  children,
}: {
  title: string;
  size: number;
  children: React.ReactNode;
}) {
  return (
    <div className="flex flex-col w-full h-full">
      <div className="shrink-0 flex items-center px-3 glass:px-4 py-1.5">
        <span className="text-xs font-medium text-foreground/70 truncate flex-1">{title}</span>
        <span className="text-xs text-muted-foreground shrink-0 ml-2">{formatSize(size)}</span>
      </div>
      <div className="flex-1 min-h-0 overflow-hidden px-2 pb-2 rounded-b-xl glass:rounded-b-[16px]">
        {children}
      </div>
    </div>
  );
}

function getTitle(detail: ItemDetail): string {
  if (detail.file_name) return detail.file_name;
  if (detail.content_type === "image" && detail.image_path) {
    const parts = detail.image_path.split("/");
    return parts[parts.length - 1] || "Image";
  }
  if (detail.file_path) {
    const parts = detail.file_path.split("/");
    return parts[parts.length - 1] || "File";
  }
  return detail.content_type === "image" ? "Image" : "File";
}

/** Semi-transparent card for text-based content — readable against glassmorphism */
function ReadableCard({ itemId, children }: { itemId: string; children: React.ReactNode }) {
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
        selectedText.length > 0 ? copyTextToClipboard(selectedText) : copyWholeItem();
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

function PlainTextPreview({ text }: { text: string }) {
  return (
    <pre className="text-sm text-foreground whitespace-pre-wrap break-words font-mono leading-relaxed">
      {text}
    </pre>
  );
}

function RichTextPreview({ html, fallback }: { html?: string; fallback: string }) {
  const theme = document.documentElement.dataset.theme === "light" ? "light" : "dark";
  const cleaned = useMemo(() => (html ? sanitizeRichTextHtml(html, theme) : ""), [html, theme]);
  if (!html) {
    return <PlainTextPreview text={fallback} />;
  }

  return (
    <div
      className="text-sm text-foreground prose prose-sm max-w-none"
      dangerouslySetInnerHTML={{ __html: cleaned }}
    />
  );
}

function ImagePreview({ itemId, imagePath }: { itemId: string; imagePath?: string }) {
  const assetUrl = imagePath ? convertFileSrc(imagePath) : null;
  const [loaded, setLoaded] = useState(false);
  // A large original takes 100ms+ to read and decode; its thumbnail is there at once.
  const placeholder = useThumbnail(assetUrl ? itemId : null);

  if (!assetUrl) {
    return (
      <div className="flex flex-col items-center justify-center w-full h-full gap-2 text-muted-foreground">
        <ImageIcon size={48} />
        <span className="text-sm">Image not available</span>
      </div>
    );
  }

  return (
    <div className="relative w-full h-full">
      {placeholder && !loaded && (
        <img
          src={placeholder}
          alt=""
          aria-hidden
          className="absolute inset-0 w-full h-full object-contain rounded-md"
        />
      )}
      <img
        src={assetUrl}
        alt="Preview"
        onLoad={() => setLoaded(true)}
        className="relative w-full h-full object-contain rounded-md"
      />
    </div>
  );
}

const TEXT_EXTENSIONS = new Set([
  "txt",
  "md",
  "json",
  "js",
  "ts",
  "jsx",
  "tsx",
  "py",
  "rs",
  "css",
  "html",
  "xml",
  "yaml",
  "yml",
  "toml",
  "log",
  "csv",
  "sh",
  "bash",
  "zsh",
  "fish",
  "c",
  "cpp",
  "h",
  "hpp",
  "java",
  "kt",
  "go",
  "rb",
  "php",
  "swift",
  "sql",
  "env",
  "gitignore",
  "dockerfile",
  "makefile",
  "conf",
  "ini",
  "cfg",
]);

const IMAGE_EXTENSIONS = new Set(["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg"]);

function getFileExtension(path?: string, name?: string): string {
  const source = name || path || "";
  const dot = source.lastIndexOf(".");
  return dot >= 0 ? source.slice(dot + 1).toLowerCase() : "";
}

function FileContent({
  itemId,
  filePath,
  fileName,
  contentSize,
}: {
  itemId: string;
  filePath?: string;
  fileName?: string;
  contentSize: number;
}) {
  const ext = getFileExtension(filePath, fileName);

  if (IMAGE_EXTENSIONS.has(ext) && filePath) {
    return <ImagePreview key={itemId} itemId={itemId} imagePath={filePath} />;
  }

  if (TEXT_EXTENSIONS.has(ext) && filePath) {
    return (
      <ReadableCard itemId={itemId}>
        <TextFilePreview filePath={filePath} />
      </ReadableCard>
    );
  }

  // Fallback: file metadata display
  return (
    <div className="flex flex-col items-center justify-center h-full gap-4">
      <div className="w-20 h-20 rounded-2xl bg-overlay flex items-center justify-center">
        <File size={40} className="text-muted-foreground" />
      </div>
      <div className="text-center space-y-1">
        <p className="text-base font-medium text-foreground">{fileName || "Unknown file"}</p>
        <p className="text-sm text-muted-foreground">{formatSize(contentSize)}</p>
        {filePath && (
          <p className="text-xs text-muted-foreground/60 max-w-md truncate">{filePath}</p>
        )}
      </div>
    </div>
  );
}

function TextFilePreview({ filePath }: { filePath: string }) {
  const [result, setResult] = useState<{
    filePath: string;
    data: FilePreviewData | null;
    error: boolean;
  }>({ filePath, data: null, error: false });
  const data = result.filePath === filePath ? result.data : null;
  const error = result.filePath === filePath && result.error;

  useEffect(() => {
    let cancelled = false;
    invoke<FilePreviewData>("read_file_preview", { path: filePath })
      .then((nextData) => {
        if (!cancelled) setResult({ filePath, data: nextData, error: false });
      })
      .catch(() => {
        if (!cancelled) setResult({ filePath, data: null, error: true });
      });
    return () => {
      cancelled = true;
    };
  }, [filePath]);

  if (error) {
    return (
      <div className="flex items-center justify-center h-full text-muted-foreground text-sm">
        File not available
      </div>
    );
  }

  if (!data) {
    return (
      <div className="flex items-center justify-center h-full text-muted-foreground text-xs">
        Loading...
      </div>
    );
  }

  return (
    <div>
      <pre className="text-sm text-foreground whitespace-pre-wrap break-words font-mono leading-relaxed">
        {data.content}
      </pre>
      {data.truncated && (
        <p className="text-xs text-muted-foreground/60 mt-2 italic">
          Truncated ({data.total_lines} lines total)
        </p>
      )}
    </div>
  );
}

// --- Helpers ---

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

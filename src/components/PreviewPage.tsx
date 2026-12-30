import { NoteTitle } from "./NoteTitle";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { invoke } from "@tauri-apps/api/core";
import { emitTo } from "@tauri-apps/api/event";
import { forgetThumbnails } from "../hooks/useThumbnail";
import { useSettingsStore } from "../stores/settings-store";
import type { ItemDetail, PreviewResponse } from "../lib/types";
import { createPreviewPoller } from "../lib/preview-poller";
import { formatSize } from "../lib/time";
import { FilePreview } from "./preview/FilePreview";
import { HtmlContent } from "./preview/HtmlContent";
import { ImagePreview } from "./preview/ImagePreview";
import { PlainTextPreview, ReadableCard } from "./preview/ReadableCard";

export function PreviewPage() {
  const [detail, setDetail] = useState<ItemDetail | null>(null);
  const [loading, setLoading] = useState(true);
  const [closing, setClosing] = useState(false);
  const { t } = useTranslation();
  const loadSettings = useSettingsStore((s) => s.loadSettings);
  const lastRef = useRef<{ id: string | null; revision: number }>({ id: null, revision: 0 });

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
          knownId: lastRef.current.id,
          knownRevision: lastRef.current.revision,
        }),
      onResponse: (resp) => {
        // Parked (hidden) counts as closed, so the next show replays the entrance
        // even when the preview was hidden without its exit animation.
        setClosing(resp.closing || resp.active === false || closeRequested);
        if (resp.detail) {
          lastRef.current = { id: resp.detail.id, revision: resp.detail.revision ?? 0 };
          setDetail(resp.detail);
        } else if (resp.active === false && lastRef.current.revision > 0) {
          // Let go of the file: a hidden video would keep playing, and Windows would
          // not let anyone delete it. It is sent again when the preview reopens.
          lastRef.current = { id: null, revision: 0 };
          setDetail(null);
          // A file may be edited and copied again before the next opening.
          forgetThumbnails();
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

  if (!detail) {
    return (
      <div className="h-screen w-screen flex items-center justify-center text-muted-foreground text-xs">
        {loading && t("preview.loading")}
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
        <PreviewContent detail={detail} closing={closing} />
      </div>
    </div>
  );
}

function PreviewContent({ detail, closing }: { detail: ItemDetail; closing: boolean }) {
  return (
    <div className="flex h-full flex-col">
      {detail.note_title && (
        <div className="max-h-24 shrink-0 overflow-y-auto px-3 py-2 select-none">
          <NoteTitle title={detail.note_title} expanded />
        </div>
      )}
      <div className="min-h-0 flex-1">
        <ItemPreviewBody detail={detail} closing={closing} />
      </div>
    </div>
  );
}

function ItemPreviewBody({ detail, closing }: { detail: ItemDetail; closing: boolean }) {
  const { t } = useTranslation();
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
        <WithTitleBar title={t("card.image")} info={formatSize(detail.content_size)}>
          <ImagePreview key={detail.id} itemId={detail.id} path={detail.image_path} />
        </WithTitleBar>
      );
    case "file":
      return (
        <WithTitleBar title={fileTitle(detail, t)} info={fileInfo(detail)}>
          <FilePreview key={`${detail.id}:${detail.revision}`} detail={detail} closing={closing} />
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
  info,
  children,
}: {
  title: string;
  info: string;
  children: React.ReactNode;
}) {
  return (
    <div className="flex flex-col w-full h-full">
      <div className="shrink-0 flex items-center px-3 glass:px-4 py-1.5">
        <span className="text-xs font-medium text-foreground/70 truncate flex-1">{title}</span>
        <span className="text-xs text-muted-foreground shrink-0 ml-2">{info}</span>
      </div>
      <div className="flex-1 min-h-0 overflow-hidden px-2 pb-2 rounded-b-xl glass:rounded-b-[16px]">
        {children}
      </div>
    </div>
  );
}

function fileTitle(detail: ItemDetail, t: TFunction): string {
  const entries = detail.file?.kind === "multiple" ? detail.file.entries : undefined;
  if (entries?.total) return t("card.fileCount", { count: entries.total });
  return detail.file_name || detail.file_path || t("card.unknownFile");
}

function fileInfo({ file, content_size }: ItemDetail): string {
  const encoding = file?.text && file.text.encoding !== "UTF-8" ? file.text.encoding : "";
  const size = content_size ? formatSize(content_size) : "";
  return [encoding, size].filter(Boolean).join(" \u00B7 ");
}

function RichTextPreview({ html, fallback }: { html?: string; fallback: string }) {
  if (!html) {
    return <PlainTextPreview text={fallback} />;
  }
  return <HtmlContent html={html} className="prose prose-sm max-w-none" />;
}

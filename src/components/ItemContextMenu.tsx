import { useNoteEditorStore } from "../stores/note-editor-store";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Clipboard,
  ClipboardPaste,
  ExternalLink,
  FileText,
  FolderSearch,
  ImageIcon,
  Pencil,
  Route,
  Star,
  Trash2,
} from "lucide-react";
import { platform } from "@tauri-apps/plugin-os";
import type { ClipboardItem, FileStatus } from "../lib/types";
import {
  pasteItem,
  copyFilePath,
  copyToClipboard,
  openFile,
  pasteAsPlainText,
  pasteThumbnail,
  revealFile,
} from "../lib/paste";
import { useClipboardStore } from "../stores/clipboard-store";
import { useCopyHud } from "../stores/copy-hud-store";
import { invoke } from "@tauri-apps/api/core";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "./ui/context-menu";

interface ItemContextMenuProps {
  item: ClipboardItem;
  children: React.ReactNode;
}

export function ItemContextMenu({ item, children }: ItemContextMenuProps) {
  const { t } = useTranslation();
  const deleteItem = useClipboardStore((s) => s.deleteItem);
  const toggleFavorite = useClipboardStore((s) => s.toggleFavorite);

  const showHud = useCopyHud((s) => s.show);

  const handlePaste = () => pasteItem(item);
  const handlePastePlain = () => pasteAsPlainText(item);
  const handleCopy = () => copyToClipboard(item).then((copied) => copied && showHud());
  const handleCopyPath = () => copyFilePath(item).then((copied) => copied && showHud());

  // Checked when the menu opens: only then does it matter which actions still work.
  const isFile = item.content_type === "file";
  const [status, setStatus] = useState<FileStatus | null>(null);
  const lost = status !== null && status.total > 0 && status.missing === status.total;
  const latestCheck = useRef(0);
  const handleOpenChange = (open: boolean) => {
    if (!open || !isFile) return;
    const check = ++latestCheck.current;
    invoke<FileStatus>("get_file_status", { id: item.id })
      // A slow answer to an earlier opening says nothing about now.
      .then((value) => check === latestCheck.current && setStatus(value))
      .catch((e) => console.error("Failed to check file:", e));
  };

  const handleToggleFavorite = () => toggleFavorite(item.id);

  const handleDelete = () => deleteItem(item.id);

  const handleOpenInBrowser = () => {
    if (item.content_type === "link" && item.plain_text) {
      invoke("open_url", { url: item.plain_text }).catch((e) =>
        console.error("Failed to open URL:", e),
      );
    }
  };

  return (
    <ContextMenu onOpenChange={handleOpenChange}>
      <ContextMenuTrigger asChild>{children}</ContextMenuTrigger>
      <ContextMenuContent
        className="min-w-[180px]"
        onCloseAutoFocus={(event) => {
          if (useNoteEditorStore.getState().editing) event.preventDefault();
        }}
      >
        <ContextMenuItem onSelect={handlePaste}>
          <ClipboardPaste size={14} />
          {t("context.paste")}
        </ContextMenuItem>
        <ContextMenuItem onSelect={handlePastePlain}>
          <FileText size={14} />
          {t("context.pasteAsPlainText")}
        </ContextMenuItem>
        <ContextMenuItem onSelect={handleCopy}>
          <Clipboard size={14} />
          {t("context.copyToClipboard")}
        </ContextMenuItem>
        {isFile && (
          <>
            {lost && status.has_thumbnail && (
              <ContextMenuItem onSelect={() => pasteThumbnail(item)}>
                <ImageIcon size={14} />
                {t("context.pasteThumbnail")}
              </ContextMenuItem>
            )}
            <ContextMenuSeparator />
            {(item.file_count ?? 1) === 1 && (
              <ContextMenuItem disabled={lost} onSelect={() => openFile(item)}>
                <ExternalLink size={14} />
                {t("context.open")}
              </ContextMenuItem>
            )}
            <ContextMenuItem disabled={lost} onSelect={() => revealFile(item)}>
              <FolderSearch size={14} />
              {t(platform() === "macos" ? "context.revealFinder" : "context.revealExplorer")}
            </ContextMenuItem>
            <ContextMenuItem onSelect={handleCopyPath}>
              <Route size={14} />
              {t("context.copyPath")}
            </ContextMenuItem>
          </>
        )}
        {item.content_type === "link" && (
          <>
            <ContextMenuSeparator />
            <ContextMenuItem onSelect={handleOpenInBrowser}>
              <ExternalLink size={14} />
              {t("context.openInBrowser")}
            </ContextMenuItem>
          </>
        )}
        <ContextMenuSeparator />
        <ContextMenuItem onSelect={handleToggleFavorite}>
          <Star size={14} />
          {item.is_favorited ? t("context.unfavorite") : t("context.favorite")}
        </ContextMenuItem>
        <ContextMenuItem onSelect={() => useNoteEditorStore.getState().open(item)}>
          <Pencil size={14} />
          {item.note_title ? t("note.edit") : t("note.add")}
        </ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem variant="destructive" onSelect={handleDelete}>
          <Trash2 size={14} />
          {t("context.delete")}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}

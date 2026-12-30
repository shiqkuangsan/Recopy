import { useNoteEditorStore } from "../stores/note-editor-store";
import { useRef, useState } from "react";
import { Slot } from "radix-ui";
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
import { showNativeMenu, type MenuAction } from "../lib/native-menu";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "./ui/context-menu";

/** The native menu cannot change once open, so a volume that does not answer must not hold it up. */
const STATUS_WAIT_MS = 150;
let latestNativeMenu = 0;

const isLost = (status: FileStatus | null) =>
  status !== null && status.total > 0 && status.missing === status.total;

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
  const lost = isLost(status);
  const latestCheck = useRef(0);
  const checkFile = () => invoke<FileStatus>("get_file_status", { id: item.id });
  const handleOpenChange = (open: boolean) => {
    if (!open || !isFile) return;
    const check = ++latestCheck.current;
    checkFile()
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

  const statusForNativeMenu = async () => {
    if (!isFile) return null;
    const timeout = new Promise<null>((resolve) => setTimeout(resolve, STATUS_WAIT_MS, null));
    try {
      return await Promise.race([checkFile(), timeout]);
    } catch (e) {
      console.error("Failed to check file:", e);
      return null;
    }
  };

  const openNativeMenu = async (event: React.MouseEvent) => {
    event.preventDefault();
    const request = ++latestNativeMenu;
    const fileStatus = await statusForNativeMenu();
    if (request !== latestNativeMenu) return;

    const fileLost = isLost(fileStatus);
    const action = (
      id: string,
      label: string,
      symbol: string,
      run: () => void,
      disabled = false,
    ): MenuAction => ({ id, label, symbol, run, disabled });

    const items: (MenuAction | null)[] = [
      action("paste", t("context.paste"), "doc.on.clipboard", handlePaste),
      action("paste-plain", t("context.pasteAsPlainText"), "text.alignleft", handlePastePlain),
      action("copy", t("context.copyToClipboard"), "doc.on.doc", handleCopy),
    ];
    if (isFile) {
      if (fileLost && fileStatus?.has_thumbnail) {
        items.push(
          action("paste-thumbnail", t("context.pasteThumbnail"), "photo", () =>
            pasteThumbnail(item),
          ),
        );
      }
      items.push(null);
      if ((item.file_count ?? 1) === 1) {
        items.push(
          action("open", t("context.open"), "arrow.up.forward.app", () => openFile(item), fileLost),
        );
      }
      items.push(
        action("reveal", t("context.revealFinder"), "folder", () => revealFile(item), fileLost),
        action(
          "copy-path",
          t("context.copyPath"),
          "point.topleft.down.curvedto.point.bottomright.up",
          handleCopyPath,
        ),
      );
    }
    if (item.content_type === "link") {
      items.push(null, action("open", t("context.openInBrowser"), "safari", handleOpenInBrowser));
    }
    items.push(
      null,
      item.is_favorited
        ? action("favorite", t("context.unfavorite"), "star.slash", handleToggleFavorite)
        : action("favorite", t("context.favorite"), "star", handleToggleFavorite),
      action("note", item.note_title ? t("note.edit") : t("note.add"), "square.and.pencil", () =>
        useNoteEditorStore.getState().open(item),
      ),
      null,
      action("delete", t("context.delete"), "trash", handleDelete),
    );
    await showNativeMenu(items).catch((e) => console.error("Failed to show context menu:", e));
  };

  if (document.documentElement.dataset.platform === "macos") {
    return <Slot.Root onContextMenu={openNativeMenu}>{children}</Slot.Root>;
  }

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
            {lost && status?.has_thumbnail && (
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
              {t("context.revealExplorer")}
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

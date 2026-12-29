import { useNoteEditorStore } from "../stores/note-editor-store";
import { Pencil } from "lucide-react";
import { Slot } from "radix-ui";
import { useTranslation } from "react-i18next";
import { Clipboard, ClipboardPaste, ExternalLink, FileText, Star, Trash2 } from "lucide-react";
import type { ClipboardItem } from "../lib/types";
import { pasteItem, copyToClipboard, pasteAsPlainText } from "../lib/paste";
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
  const handleCopy = () => copyToClipboard(item).then(() => showHud());

  const handleToggleFavorite = () => toggleFavorite(item.id);

  const handleDelete = () => deleteItem(item.id);

  const handleOpenInBrowser = () => {
    if (item.content_type === "link" && item.plain_text) {
      invoke("open_url", { url: item.plain_text }).catch((e) =>
        console.error("Failed to open URL:", e),
      );
    }
  };

  const openNativeMenu = (event: React.MouseEvent) => {
    event.preventDefault();
    const action = (id: string, label: string, symbol: string, run: () => void): MenuAction => ({
      id,
      label,
      symbol,
      run,
    });
    const linkActions =
      item.content_type === "link"
        ? [null, action("open", t("context.openInBrowser"), "safari", handleOpenInBrowser)]
        : [];
    void showNativeMenu([
      action("paste", t("context.paste"), "doc.on.clipboard", handlePaste),
      action("paste-plain", t("context.pasteAsPlainText"), "text.alignleft", handlePastePlain),
      action("copy", t("context.copyToClipboard"), "doc.on.doc", handleCopy),
      ...linkActions,
      null,
      item.is_favorited
        ? action("favorite", t("context.unfavorite"), "star.slash", handleToggleFavorite)
        : action("favorite", t("context.favorite"), "star", handleToggleFavorite),
      action("note", item.note_title ? t("note.edit") : t("note.add"), "square.and.pencil", () =>
        useNoteEditorStore.getState().open(item),
      ),
      null,
      action("delete", t("context.delete"), "trash", handleDelete),
    ]).catch((e) => console.error("Failed to show context menu:", e));
  };

  if (document.documentElement.dataset.platform === "macos") {
    return <Slot.Root onContextMenu={openNativeMenu}>{children}</Slot.Root>;
  }

  return (
    <ContextMenu>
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

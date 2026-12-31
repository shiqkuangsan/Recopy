import { invoke } from "@tauri-apps/api/core";
import type { ClipboardItem, ItemDetail } from "./types";
import { useClipboardStore } from "../stores/clipboard-store";
import { useSettingsStore } from "../stores/settings-store";
import { useSearchHistoryStore } from "../stores/search-history-store";
import { useToastStore } from "../stores/toast-store";
import i18n from "../i18n";
import { openAccessibilitySettings } from "./accessibility";

/** Error of every command that needs a file which no longer exists. */
const SOURCE_MISSING = "source_missing";

/** Error of a paste that reached the clipboard but may not press Cmd+V (macOS). */
const PASTE_NOT_ALLOWED = "paste_not_allowed";

/** The panel stays open when an action fails, so it can say why. */
export function reportFailure(error: unknown, fallbackKey = "toast.pasteFailed") {
  if (error === PASTE_NOT_ALLOWED) {
    useToastStore.getState().show(i18n.t("toast.pasteNotAllowed"), {
      label: i18n.t("toast.openSettings"),
      run: () => {
        openAccessibilitySettings().catch((e) => {
          console.error("Failed to open Accessibility settings:", e);
          useToastStore.getState().show(i18n.t("toast.settingsFailed"));
        });
      },
    });
    return;
  }
  const key = error === SOURCE_MISSING ? "toast.sourceMissing" : fallbackKey;
  useToastStore.getState().show(i18n.t(key));
}

function searchSnapshot() {
  const { searchQuery, panelShowVersion } = useClipboardStore.getState();
  return { searchQuery, panelShowVersion };
}

async function completeSearchUse(snapshot: ReturnType<typeof searchSnapshot>, hidesPanel: boolean) {
  const current = useClipboardStore.getState();
  // Do not reset a new interaction started while the native command was pending.
  if (
    current.searchQuery !== snapshot.searchQuery ||
    current.panelShowVersion !== snapshot.panelShowVersion
  )
    return;
  useSearchHistoryStore.getState().finish();
  if (
    hidesPanel &&
    snapshot.searchQuery.trim() &&
    useSettingsStore.getState().settings.clear_search_after_use === "true"
  ) {
    await current.clearSearch();
  }
}

/**
 * Write clipboard item content back to the system clipboard,
 * then optionally simulate Cmd+V to paste into the frontmost app.
 * Resolves to whether that worked; the user has been told if not.
 */
export async function pasteItem(item: ClipboardItem, autoPaste = true): Promise<boolean> {
  const snapshot = searchSnapshot();
  try {
    await invoke("paste_clipboard_item", {
      id: item.id,
      autoPaste,
    });
  } catch (e) {
    console.error("Failed to paste item:", e);
    reportFailure(e, autoPaste ? undefined : "toast.copyFailed");
    return false;
  }
  await completeSearchUse(snapshot, autoPaste);
  return true;
}

/**
 * Copy item content to clipboard without pasting.
 */
export async function copyToClipboard(item: ClipboardItem): Promise<boolean> {
  return pasteItem(item, false);
}

/**
 * Copy exact plain text taken from an item without pasting or changing window focus.
 */
export async function copyTextToClipboard(id: string, text: string): Promise<void> {
  const snapshot = searchSnapshot();
  await invoke("copy_text_to_clipboard", { id, text });
  await completeSearchUse(snapshot, false);
}

/**
 * Paste item as plain text (strip rich formatting).
 */
export async function pasteAsPlainText(item: ClipboardItem): Promise<void> {
  const snapshot = searchSnapshot();
  try {
    await invoke("paste_as_plain_text", {
      id: item.id,
    });
    await completeSearchUse(snapshot, true);
  } catch (e) {
    console.error("Failed to paste as plain text:", e);
    reportFailure(e);
  }
}

/** Paste the thumbnail, all that is left of a picture whose file is gone. */
export async function pasteThumbnail(item: ClipboardItem): Promise<void> {
  const snapshot = searchSnapshot();
  try {
    await invoke("paste_thumbnail", { id: item.id });
    await completeSearchUse(snapshot, true);
  } catch (e) {
    console.error("Failed to paste thumbnail:", e);
    reportFailure(e);
  }
}

/** Copy the location(s) of a file item. The list only holds a shortened text. */
export async function copyFilePath(item: ClipboardItem): Promise<boolean> {
  try {
    const detail = await invoke<ItemDetail>("get_item_detail", { id: item.id });
    await copyTextToClipboard(item.id, detail.plain_text);
    return true;
  } catch (e) {
    console.error("Failed to copy path:", e);
    reportFailure(e, "toast.copyFailed");
    return false;
  }
}

export async function openFile(item: ClipboardItem): Promise<void> {
  await runFileAction("open_file_item", item);
}

export async function revealFile(item: ClipboardItem): Promise<void> {
  await runFileAction("reveal_file_item", item);
}

async function runFileAction(command: string, item: ClipboardItem) {
  try {
    await invoke(command, { id: item.id });
  } catch (e) {
    console.error(`Failed to run ${command}:`, e);
    reportFailure(e, "toast.openFailed");
  }
}

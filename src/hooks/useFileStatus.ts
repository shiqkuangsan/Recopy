import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { ClipboardItem, FileStatus } from "../lib/types";
import { useClipboardStore } from "../stores/clipboard-store";

/** Whether an item's files are still there. Asked again each time the panel opens. */
export function useFileStatus(item: ClipboardItem): FileStatus | null {
  const panelShowVersion = useClipboardStore((s) => s.panelShowVersion);
  const [status, setStatus] = useState<{ id: string; value: FileStatus } | null>(null);

  useEffect(() => {
    let cancelled = false;
    invoke<FileStatus | null>("get_file_status", { id: item.id })
      .then((value) => {
        if (!cancelled && value) setStatus({ id: item.id, value });
      })
      .catch((e) => console.error("Failed to check file:", e));
    return () => {
      cancelled = true;
    };
  }, [item, panelShowVersion]);

  return status?.id === item.id ? status.value : null;
}

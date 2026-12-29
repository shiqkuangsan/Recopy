import { invoke } from "@tauri-apps/api/core";

export interface MenuAction {
  id: string;
  label: string;
  /** SF Symbol name for the native macOS menu. */
  symbol: string;
  run: () => void;
}

/** `null` separates groups. */
export async function showNativeMenu(actions: (MenuAction | null)[]) {
  const chosen = await invoke<string | null>("show_context_menu", {
    items: actions.map((a) => a && { id: a.id, label: a.label, symbol: a.symbol }),
  });
  actions.find((action) => action?.id === chosen)?.run();
}

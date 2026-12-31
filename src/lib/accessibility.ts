import { invoke } from "@tauri-apps/api/core";

/** Open the macOS page where Recopy is allowed to press Cmd+V. */
export function openAccessibilitySettings(): Promise<void> {
  return invoke("open_url", {
    url: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
  });
}

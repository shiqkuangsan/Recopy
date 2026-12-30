import { version } from "@tauri-apps/plugin-os";

/** macOS 26 introduced Liquid Glass. Rust decides the same in supports_liquid_glass(). */
export function isLiquidGlassVersion(osVersion: string) {
  return Number.parseInt(osVersion, 10) >= 26;
}

export function hasLiquidGlass(isMac: boolean) {
  if (!isMac) return false;
  try {
    return isLiquidGlassVersion(version());
  } catch {
    return false; // Not inside Tauri (plain browser, tests)
  }
}

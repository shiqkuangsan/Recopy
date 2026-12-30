import { readFileSync } from "node:fs";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { hasLiquidGlass, isLiquidGlassVersion } from "../glass";

const version = vi.fn();
vi.mock("@tauri-apps/plugin-os", () => ({ version: () => version() }));

describe("Liquid Glass detection", () => {
  beforeEach(() => {
    version.mockReset();
  });

  it("starts at macOS 26", () => {
    expect(isLiquidGlassVersion("15.7.1")).toBe(false);
    expect(isLiquidGlassVersion("26.0")).toBe(true);
    expect(isLiquidGlassVersion("27.3.0")).toBe(true);
    expect(isLiquidGlassVersion("")).toBe(false);
  });

  it("is off on other platforms, whatever their version number", () => {
    version.mockReturnValue("26.0");
    expect(hasLiquidGlass(false)).toBe(false);
    expect(hasLiquidGlass(true)).toBe(true);
  });

  it("falls back to the classic look when the OS version is unavailable", () => {
    version.mockImplementation(() => {
      throw new Error("not in Tauri");
    });
    expect(hasLiquidGlass(true)).toBe(false);
  });
});

describe("window corners", () => {
  // The native glass and the web content are clipped separately, so a mismatch
  // shows up as a second outline at the corners.
  it("use the same radii in CSS and Rust", () => {
    const css = readFileSync("src/index.css", "utf8");
    const rust = readFileSync("src-tauri/src/platform/macos.rs", "utf8");
    const cssRadii = (name: string) =>
      [...css.matchAll(new RegExp(`--radius-${name}: (\\d+)px`, "g"))].map((m) => Number(m[1]));
    const rustRadius = (label: string, glass: boolean) =>
      Number(rust.match(new RegExp(`\\(${label}, ${glass}\\) => (\\d+)\\.0`))?.[1]);

    expect(cssRadii("panel")).toEqual([rustRadius("_", false), rustRadius("_", true)]);
    expect(cssRadii("preview")).toEqual([rustRadius('"preview"', false), rustRadius("_", true)]);
    expect(cssRadii("hud")).toEqual([rustRadius('"hud"', false), rustRadius('"hud"', true)]);
  });
});

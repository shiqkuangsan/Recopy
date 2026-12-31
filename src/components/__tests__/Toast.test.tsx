import { describe, it, expect, vi, beforeEach } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { Toast } from "../Toast";
import { pasteAsPlainText, pasteItem, pasteThumbnail } from "../../lib/paste";
import { useClipboardStore } from "../../stores/clipboard-store";
import { useSettingsStore } from "../../stores/settings-store";
import { useToastStore } from "../../stores/toast-store";
import type { ClipboardItem } from "../../lib/types";

const mockedInvoke = vi.mocked(invoke);
const item = { id: "item-1" } as ClipboardItem;

describe("Toast", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.spyOn(console, "error").mockImplementation(() => {});
    useToastStore.setState({ message: "", action: undefined, visible: false });
  });

  it.each([pasteItem, pasteAsPlainText, pasteThumbnail])(
    "explains a missing permission and opens the settings for it",
    async (paste) => {
      useSettingsStore.setState((state) => ({
        settings: { ...state.settings, clear_search_after_use: "true" },
      }));
      useClipboardStore.setState({ searchQuery: "order" });
      render(<Toast />);
      mockedInvoke.mockRejectedValueOnce("paste_not_allowed");
      await act(async () => {
        await paste(item);
      });

      expect(screen.getByRole("status").textContent).toContain("Accessibility permission");
      expect(useClipboardStore.getState().searchQuery).toBe("order");

      mockedInvoke.mockResolvedValueOnce(undefined);
      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "Open Settings" }));
      });
      expect(mockedInvoke).toHaveBeenLastCalledWith("open_url", {
        url: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
      });
      expect(screen.queryByRole("button")).toBeNull();
    },
  );

  it("shows other failures without a button", async () => {
    render(<Toast />);
    mockedInvoke.mockRejectedValueOnce("source_missing");
    await act(async () => {
      await pasteItem(item);
    });
    expect(screen.getByRole("status").textContent).toBe("The source file is gone");
    expect(screen.queryByRole("button")).toBeNull();
  });
});

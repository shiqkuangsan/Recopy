import { invoke } from "@tauri-apps/api/core";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ClipboardItem } from "../../lib/types";
import { useClipboardStore } from "../../stores/clipboard-store";
import { ItemContextMenu } from "../ItemContextMenu";

const item: ClipboardItem = {
  id: "1",
  content_type: "link",
  plain_text: "https://example.com",
  source_app: "com.test",
  source_app_name: "TestApp",
  content_size: 19,
  content_hash: "abc",
  is_favorited: false,
  created_at: "2026-02-23 10:00:00",
  updated_at: "2026-02-23 10:00:00",
};

const openMenu = () => {
  render(
    <ItemContextMenu item={item}>
      <button type="button">card</button>
    </ItemContextMenu>,
  );
  fireEvent.contextMenu(screen.getByText("card"));
};

const nativeMenuCall = () =>
  vi.mocked(invoke).mock.calls.find(([command]) => command === "show_context_menu");

describe("ItemContextMenu", () => {
  const toggleFavorite = vi.fn();
  const deleteItem = vi.fn();

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    toggleFavorite.mockReset();
    deleteItem.mockReset();
    useClipboardStore.setState({ toggleFavorite, deleteItem } as never);
  });
  afterEach(() => document.documentElement.removeAttribute("data-platform"));

  it("opens a native menu on macOS and runs the chosen action", async () => {
    document.documentElement.dataset.platform = "macos";
    vi.mocked(invoke).mockResolvedValue("favorite");
    openMenu();

    await waitFor(() => expect(toggleFavorite).toHaveBeenCalledWith("1"));
    const { items } = nativeMenuCall()?.[1] as { items: ({ id: string } | null)[] };
    expect(items.map((entry) => entry?.id ?? "-").join(" ")).toBe(
      "paste paste-plain copy - open - favorite note - delete",
    );
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("does nothing when the native menu is dismissed", async () => {
    document.documentElement.dataset.platform = "macos";
    vi.mocked(invoke).mockResolvedValue(null);
    openMenu();

    await waitFor(() => expect(nativeMenuCall()).toBeDefined());
    await Promise.resolve();
    expect(toggleFavorite).not.toHaveBeenCalled();
    expect(deleteItem).not.toHaveBeenCalled();
  });

  it("keeps the in-page menu on other platforms", () => {
    document.documentElement.dataset.platform = "other";
    openMenu();

    expect(screen.getByRole("menu")).toBeTruthy();
    expect(nativeMenuCall()).toBeUndefined();
  });
});

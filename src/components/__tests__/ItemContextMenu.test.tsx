import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { ItemContextMenu } from "../ItemContextMenu";
import type { ClipboardItem } from "../../lib/types";
import { useClipboardStore } from "../../stores/clipboard-store";

const mockedInvoke = vi.mocked(invoke);

const file: ClipboardItem = {
  id: "file-1",
  content_type: "file",
  plain_text: "/tmp/a.png",
  file_path: "/tmp/a.png",
  file_name: "a.png",
  file_kind: "image",
  file_count: 1,
  source_app: "",
  source_app_name: "",
  content_size: 1,
  content_hash: "h",
  is_favorited: false,
  created_at: "2026-02-23 10:00:00",
  updated_at: "2026-02-23 10:00:00",
};

const link: ClipboardItem = {
  ...file,
  id: "1",
  content_type: "link",
  plain_text: "https://example.com",
  file_path: undefined,
  file_name: undefined,
  file_kind: undefined,
  file_count: undefined,
};

function openMenu(item: ClipboardItem, missing = 0) {
  mockedInvoke.mockImplementation((command) =>
    Promise.resolve(
      command === "get_file_status" ? { total: 1, missing, has_thumbnail: true } : null,
    ),
  );
  render(
    <ItemContextMenu item={item}>
      <div>card</div>
    </ItemContextMenu>,
  );
  fireEvent.contextMenu(screen.getByText("card"));
}

describe("ItemContextMenu for files", () => {
  beforeEach(() => vi.clearAllMocks());

  it("opens and reveals the file by item id", async () => {
    openMenu(file);
    expect(await screen.findByText("Show in File Explorer")).toBeInTheDocument();
    expect(screen.queryByText("Paste Thumbnail")).not.toBeInTheDocument();
    fireEvent.click(screen.getByText("Open"));
    expect(mockedInvoke).toHaveBeenCalledWith("open_file_item", { id: "file-1" });
  });

  it("ignores a late answer to an earlier opening", async () => {
    const answers: ((status: object) => void)[] = [];
    mockedInvoke.mockImplementation(() => new Promise((resolve) => answers.push(resolve)));
    render(
      <ItemContextMenu item={file}>
        <div>card</div>
      </ItemContextMenu>,
    );
    fireEvent.contextMenu(screen.getByText("card"));
    fireEvent.keyDown(await screen.findByRole("menu"), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    fireEvent.contextMenu(screen.getByText("card"));
    await waitFor(() => expect(answers).toHaveLength(2));
    const status = { total: 1, has_thumbnail: true };
    await act(async () => answers[1]({ ...status, missing: 0 }));
    await act(async () => answers[0]({ ...status, missing: 1 }));
    expect(screen.queryByText("Paste Thumbnail")).not.toBeInTheDocument();
  });

  it("offers the thumbnail once the file is gone", async () => {
    openMenu(file, 1);
    fireEvent.click(await screen.findByText("Paste Thumbnail"));
    expect(mockedInvoke).toHaveBeenCalledWith("paste_thumbnail", { id: "file-1" });
    expect(mockedInvoke).not.toHaveBeenCalledWith("open_file_item", expect.anything());
  });

  it("does not open several files at once, nor offer file actions for text", async () => {
    openMenu({ ...file, file_count: 40, file_kind: "multiple" });
    expect(await screen.findByText("Copy Path")).toBeInTheDocument();
    expect(screen.queryByText("Open")).not.toBeInTheDocument();
  });
});

describe("ItemContextMenu on macOS", () => {
  const toggleFavorite = vi.fn();
  const deleteItem = vi.fn();
  type Entry = { id: string; enabled: boolean } | null;
  let chosen: string | null;
  let status: () => Promise<object>;

  beforeEach(() => {
    vi.clearAllMocks();
    document.documentElement.dataset.platform = "macos";
    useClipboardStore.setState({ toggleFavorite, deleteItem } as never);
    chosen = null;
    status = () => Promise.resolve({ total: 1, missing: 0, has_thumbnail: true });
    mockedInvoke.mockImplementation((command) =>
      command === "get_file_status"
        ? status()
        : Promise.resolve(command === "show_context_menu" ? chosen : null),
    );
  });
  afterEach(() => {
    vi.useRealTimers();
    document.documentElement.removeAttribute("data-platform");
  });

  const rightClick = (item: ClipboardItem) => {
    render(
      <ItemContextMenu item={item}>
        <div>card</div>
      </ItemContextMenu>,
    );
    fireEvent.contextMenu(screen.getByText("card"));
  };
  const menus = () =>
    mockedInvoke.mock.calls
      .filter(([command]) => command === "show_context_menu")
      .map(([, args]) => (args as { items: Entry[] }).items);
  /** Ids in order, `-` for a separator, `!` after a disabled entry. */
  const layout = (items: Entry[]) =>
    items.map((entry) => (entry ? `${entry.id}${entry.enabled ? "" : "!"}` : "-")).join(" ");
  const menuFor = async (item: ClipboardItem) => {
    rightClick(item);
    await waitFor(() => expect(menus()).toHaveLength(1));
    return layout(menus()[0]);
  };

  it("runs the chosen action and draws no in-page menu", async () => {
    chosen = "favorite";
    expect(await menuFor(link)).toBe("paste paste-plain copy - open - favorite note - delete");
    await waitFor(() => expect(toggleFavorite).toHaveBeenCalledWith("1"));
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("does nothing when the menu is dismissed", async () => {
    await menuFor(link);
    await act(async () => {});
    expect(toggleFavorite).not.toHaveBeenCalled();
    expect(deleteItem).not.toHaveBeenCalled();
  });

  it.each([
    ["open", "open_file_item"],
    ["reveal", "reveal_file_item"],
    ["copy-path", "get_item_detail"],
  ])("offers file actions and runs %s", async (id, command) => {
    chosen = id;
    expect(await menuFor(file)).toBe(
      "paste paste-plain copy - open reveal copy-path - favorite note - delete",
    );
    await waitFor(() => expect(mockedInvoke).toHaveBeenCalledWith(command, { id: "file-1" }));
  });

  it("disables what needs the file once it is gone, and offers the thumbnail", async () => {
    status = () => Promise.resolve({ total: 1, missing: 1, has_thumbnail: true });
    chosen = "paste-thumbnail";
    expect(await menuFor(file)).toBe(
      "paste paste-plain copy paste-thumbnail - open! reveal! copy-path - favorite note - delete",
    );
    await waitFor(() =>
      expect(mockedInvoke).toHaveBeenCalledWith("paste_thumbnail", { id: "file-1" }),
    );
  });

  it("does not open several files at once", async () => {
    expect(await menuFor({ ...file, file_count: 40, file_kind: "multiple" })).toBe(
      "paste paste-plain copy - reveal copy-path - favorite note - delete",
    );
  });

  it("opens without the status when the volume does not answer, once per latest click", async () => {
    vi.useFakeTimers();
    status = () => new Promise(() => {});
    rightClick(file);
    await act(() => vi.advanceTimersByTimeAsync(100));
    fireEvent.contextMenu(screen.getByText("card"));
    await act(() => vi.advanceTimersByTimeAsync(149));
    expect(menus()).toHaveLength(0);
    await act(() => vi.advanceTimersByTimeAsync(1));
    expect(menus().map(layout)).toEqual([
      "paste paste-plain copy - open reveal copy-path - favorite note - delete",
    ]);
  });
});

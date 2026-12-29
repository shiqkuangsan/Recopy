import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { ItemContextMenu } from "../ItemContextMenu";
import type { ClipboardItem } from "../../lib/types";

vi.mock("@tauri-apps/plugin-os", () => ({ platform: () => "windows" }));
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

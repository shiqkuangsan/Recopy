import { beforeEach, describe, it, expect, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { FileCard } from "../FileCard";
import type { ClipboardItem } from "../../lib/types";

const mockItem = (overrides: Partial<ClipboardItem> = {}): ClipboardItem => ({
  id: "file-1",
  content_type: "file",
  plain_text: "/Users/test/document.pdf",
  file_path: "/Users/test/document.pdf",
  file_name: "document.pdf",
  source_app: "com.apple.finder",
  source_app_name: "Finder",
  content_size: 2048576,
  content_hash: "file-hash",
  is_favorited: false,
  created_at: "2026-02-23 10:00:00",
  updated_at: "2026-02-23 10:00:00",
  ...overrides,
});

describe("FileCard", () => {
  it("renders file name and size", () => {
    render(<FileCard item={mockItem()} selected={false} onClick={vi.fn()} />);
    expect(screen.getByText("document.pdf")).toBeInTheDocument();
    expect(screen.getByText("File")).toBeInTheDocument();
  });

  it("renders file extension info", () => {
    render(<FileCard item={mockItem()} selected={false} onClick={vi.fn()} />);
    expect(screen.getByText(/· \.pdf/)).toBeInTheDocument();
  });

  it("shows file size formatted", () => {
    render(<FileCard item={mockItem()} selected={false} onClick={vi.fn()} />);
    expect(screen.getByText(/2\.0 MB/)).toBeInTheDocument();
  });

  const show = (item: Partial<ClipboardItem>) =>
    render(<FileCard item={mockItem(item)} selected={false} onClick={vi.fn()} />);
  const mockStatus = (total: number, missing: number) =>
    vi
      .mocked(invoke)
      .mockImplementation((command) =>
        Promise.resolve(command === "get_file_status" ? { total, missing } : null),
      );

  beforeEach(() => {
    vi.clearAllMocks();
    mockStatus(1, 0);
  });

  it("names the kind the backend found and does not invent an extension", () => {
    show({ file_name: "Dockerfile", file_kind: "text" });
    expect(screen.getByText("Text File")).toBeInTheDocument();
    expect(screen.queryByText(/\.dockerfile/i)).not.toBeInTheDocument();
  });

  it("shows folders without a size and several files as one", () => {
    const { unmount } = show({ file_name: "src.old", file_kind: "folder", content_size: 0 });
    expect(screen.getByText("Folder")).toBeInTheDocument();
    expect(screen.queryByText(/0 B/)).not.toBeInTheDocument();
    unmount();
    show({ file_name: "a.txt", file_kind: "multiple", file_count: 3 });
    expect(screen.getByText("3 files")).toBeInTheDocument();
  });

  it("says when some or all source files are gone", async () => {
    mockStatus(1, 1);
    const { unmount } = show({});
    expect(await screen.findByText("Source file is gone")).toBeInTheDocument();
    unmount();
    mockStatus(3, 2);
    show({ file_count: 3, file_kind: "multiple" });
    expect(await screen.findByText("2 missing")).toBeInTheDocument();
  });

  it("asks for thumbnails only where a picture says more than the icon", () => {
    show({ id: "zip", file_kind: "archive" });
    show({ id: "pdf", file_kind: "pdf" });
    const asked = vi.mocked(invoke).mock.calls.filter(([command]) => command === "get_thumbnail");
    expect(asked.map(([, args]) => args)).toEqual([{ id: "pdf" }]);
  });
});

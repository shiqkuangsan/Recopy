import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { FilePreview } from "../preview/FilePreview";
import type { FilePreview as FileData, ItemDetail } from "../../lib/types";

const mockedInvoke = vi.mocked(invoke);

const detail = (file: Partial<FileData>, name = "a.bin"): ItemDetail => ({
  id: name,
  content_type: "file",
  plain_text: `/tmp/${name}`,
  file_path: `/tmp/${name}`,
  file_name: name,
  content_size: 2048,
  revision: 3,
  file: { mode: "info", kind: "other", path: `/tmp/${name}`, missing: false, ...file },
});
const show = (item: ItemDetail) => render(<FilePreview detail={item} closing={false} />);
const text = (content: string) => ({ content, truncated: false, encoding: "UTF-8" });

describe("FilePreview", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockedInvoke.mockResolvedValue(null);
  });

  it("loads media and PDFs from disk, past the WebView's memory of older versions", () => {
    const { container, unmount } = show(detail({ mode: "pdf", kind: "pdf" }, "a.pdf"));
    expect(container.querySelector("iframe")?.src).toContain("a.pdf?r=3");
    unmount();
    const video = show(detail({ mode: "video", kind: "video" }, "a.mp4")).container;
    expect(video.querySelector("video")?.src).toContain("a.mp4?r=3");
  });

  it("takes the keyboard back from the PDF viewer when the pointer leaves", () => {
    const frame = show(detail({ mode: "pdf", kind: "pdf" }, "a.pdf")).container.querySelector(
      "iframe",
    )!;
    frame.focus();
    expect(document.activeElement).toBe(frame);
    fireEvent.mouseLeave(frame);
    expect(document.activeElement).toBe(document.body);
  });

  it("pauses playback while the preview closes", () => {
    const pause = vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
    const item = detail({ mode: "audio", kind: "audio" }, "a.mp3");
    const { rerender } = show(item);
    expect(pause).not.toHaveBeenCalled();
    rerender(<FilePreview detail={item} closing />);
    expect(pause).toHaveBeenCalled();
  });

  it("asks the system for a picture when the WebView cannot show an image", async () => {
    show(detail({ mode: "image", kind: "image" }, "a.psd"));
    fireEvent.error(screen.getByAltText("Preview"));
    await waitFor(() =>
      expect(mockedInvoke).toHaveBeenCalledWith("get_preview_picture", { id: "a.psd" }),
    );
    expect(await screen.findByText("Image not available")).toBeInTheDocument();
  });

  it("falls back to file information when nobody can draw the file", async () => {
    show(detail({ mode: "page", kind: "document" }, "a.docx"));
    expect(await screen.findByText("2.0 KB")).toBeInTheDocument();
  });

  it("says that a file is gone, and where it was", () => {
    show(detail({ kind: "pdf", path: undefined, missing: true }, "gone.pdf"));
    expect(screen.getByText("Source file is gone")).toBeInTheDocument();
    expect(screen.getByText("/tmp/gone.pdf")).toBeInTheDocument();
  });

  it("does not call a folder empty that was not read to the end", () => {
    const folder = (total: number | null) =>
      detail({ mode: "list", kind: "folder", entries: { items: [], total } });
    const { unmount } = show(folder(0));
    expect(screen.getByText("Empty folder")).toBeInTheDocument();
    unmount();
    show(folder(null));
    expect(screen.queryByText("Empty folder")).not.toBeInTheDocument();
  });

  it("shows every column of a table and says when rows are left out", () => {
    const table = (rows: number, truncated = false) => {
      const content = "a,b\n" + "1,2,3\n".repeat(rows);
      return detail({ mode: "table", kind: "text", text: { ...text(content), truncated } });
    };
    const notices = () => screen.queryAllByText("Only the beginning is shown").length;
    const { container, rerender } = show(table(500));
    expect(container.querySelectorAll("th")).toHaveLength(3);
    expect(container.querySelectorAll("tbody tr:first-child td")).toHaveLength(3);
    expect(notices()).toBe(0);
    rerender(<FilePreview detail={table(501)} closing={false} />);
    expect(container.querySelectorAll("tbody tr")).toHaveLength(500);
    expect(notices()).toBe(1);
    rerender(<FilePreview detail={table(501, true)} closing={false} />);
    expect(notices()).toBe(1);
  });

  it("lists entries with what is missing or left out", () => {
    const entry = { kind: "text" as const, size: 5, missing: false };
    show(
      detail({
        mode: "list",
        kind: "multiple",
        entries: {
          items: [
            { ...entry, name: "here.txt" },
            { ...entry, name: "gone.txt", size: null, missing: true },
          ],
          total: 7,
        },
      }),
    );
    expect(screen.getByText("5 B")).toBeInTheDocument();
    expect(screen.getByText("Source file is gone")).toBeInTheDocument();
    expect(screen.getByText("5 more")).toBeInTheDocument();
  });

  it("renders Markdown without scripts or images and keeps links out of the window", () => {
    const source =
      "# Title\n\n[site](https://example.com) [bad](javascript:alert(1))\n\n![alt](http://t/x.png)\n\n<script>alert(1)</script>";
    const { container } = show(
      detail({ mode: "markdown", kind: "text", text: text(source) }, "a.md"),
    );
    expect(screen.getByRole("heading", { name: "Title" })).toBeInTheDocument();
    expect(container.querySelector("script, img, [href^='javascript']")).toBeNull();
    const followed = fireEvent.click(screen.getByText("site"));
    expect(followed).toBe(false);
    expect(mockedInvoke).toHaveBeenCalledWith("open_url", { url: "https://example.com" });
  });

  it("renders CSV as a table and code with highlighting", async () => {
    const { unmount } = show(
      detail({ mode: "table", kind: "text", text: text("name,city\nLi,北京") }, "a.csv"),
    );
    expect(screen.getByRole("columnheader", { name: "city" })).toBeInTheDocument();
    expect(screen.getByRole("cell", { name: "北京" })).toBeInTheDocument();
    unmount();
    const { container } = show(
      detail({ mode: "text", kind: "text", text: text("const a = 1;") }, "a.ts"),
    );
    await waitFor(() => expect(container.querySelector(".hljs-keyword")).not.toBeNull());
    expect(container.textContent).toContain("const a = 1;");
  });
});

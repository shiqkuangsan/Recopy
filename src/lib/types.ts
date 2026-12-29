export type ContentType = "plain_text" | "rich_text" | "image" | "file" | "link";

/** What a file is, decided by the backend (clipboard::file_kind). */
export type FileKind =
  | "image"
  | "video"
  | "audio"
  | "pdf"
  | "document"
  | "archive"
  | "text"
  | "folder"
  | "app"
  | "multiple"
  | "other";

export interface ClipboardItem {
  id: string;
  note_title?: string;
  content_type: ContentType;
  /** Card preview for text/rich text; full content is loaded by ID. Links remain complete. */
  plain_text: string;
  thumbnail?: number[];
  image_path?: string;
  file_path?: string;
  file_name?: string;
  source_app: string;
  source_app_name: string;
  content_size: number;
  content_hash: string;
  is_favorited: boolean;
  created_at: string;
  updated_at: string;
  /** Empty for anything but files, and for old files until the backend classified them. */
  file_kind?: FileKind | "";
  file_count?: number;
}

export interface FileStatus {
  total: number;
  missing: number;
  has_thumbnail: boolean;
}

export type PreviewMode =
  "image" | "video" | "audio" | "pdf" | "page" | "text" | "markdown" | "table" | "list" | "info";

export interface PreviewEntry {
  name: string;
  kind: FileKind;
  /** Null for folders. */
  size: number | null;
  missing: boolean;
}

export interface FilePreview {
  mode: PreviewMode;
  kind: FileKind;
  /** Where the content can be read, which may be a copy kept by Recopy. */
  path?: string;
  missing: boolean;
  text?: { content: string; truncated: boolean; encoding: string };
  /** `total` is null when the listing stopped early. */
  entries?: { items: PreviewEntry[]; total: number | null };
}

export interface ItemDetail {
  id: string;
  note_title?: string;
  content_type: ContentType;
  plain_text: string;
  rich_content?: string;
  image_path?: string;
  file_path?: string;
  file_name?: string;
  content_size: number;
  file?: FilePreview;
  /** Grows each time a file is opened, since the file may have changed. 0 for the rest. */
  revision?: number;
}

export interface PreviewResponse {
  /** Null also means unchanged when knownId was supplied. */
  detail: ItemDetail | null;
  closing: boolean;
  note_title?: string | null;
  /** False while the preview is hidden: the page parks polling until woken. */
  active?: boolean;
}

export type ViewMode = "history" | "pins";
export type FilterType = "all" | "plain_text" | "rich_text" | "image" | "file" | "link";

export const FILTER_TYPES: readonly FilterType[] = [
  "all",
  "plain_text",
  "link",
  "image",
  "file",
  "rich_text",
];

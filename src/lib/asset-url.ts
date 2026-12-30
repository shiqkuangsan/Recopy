import { convertFileSrc } from "@tauri-apps/api/core";

/**
 * Asset URL of a file. The revision keeps the WebView from answering out of its own
 * memory after the file was edited.
 */
export function assetUrl(path: string, revision = 0): string {
  const url = convertFileSrc(path);
  return revision ? `${url}?r=${revision}` : url;
}

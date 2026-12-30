import { useState, useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";

// LRU cache capacity — holds ~200 blob URLs (≈10MB worst case at 50KB/thumbnail)
const LRU_CAPACITY = 200;

// Module-level LRU cache: prevents re-fetching when virtual scroll remounts cards.
// Uses Map insertion order + delete/re-set for LRU promotion.
const thumbnailCache = new Map<string, string>();

/** Promote a key to most-recently-used position. */
function lruGet(key: string): string | undefined {
  const value = thumbnailCache.get(key);
  if (value !== undefined) {
    // Move to end (most recently used)
    thumbnailCache.delete(key);
    thumbnailCache.set(key, value);
  }
  return value;
}

/** Insert into cache, evicting the least-recently-used entry if over capacity. */
function lruSet(key: string, value: string): void {
  // If key already exists, delete first so re-set moves it to the end
  if (thumbnailCache.has(key)) {
    thumbnailCache.delete(key);
  }
  thumbnailCache.set(key, value);

  // Evict oldest entries (at the front of the Map) if over capacity
  while (thumbnailCache.size > LRU_CAPACITY) {
    const oldest = thumbnailCache.keys().next().value!;
    const oldUrl = thumbnailCache.get(oldest)!;
    thumbnailCache.delete(oldest);
    URL.revokeObjectURL(oldUrl);
  }
}

/** Fetch thumbnails again when next asked: that of one item, or all of this window's. */
export function forgetThumbnails(id?: string): void {
  for (const key of id === undefined ? [...thumbnailCache.keys()] : [id]) {
    const url = thumbnailCache.get(key);
    if (url === undefined) continue;
    thumbnailCache.delete(key);
    URL.revokeObjectURL(url);
  }
}

/**
 * get_thumbnail returns raw bytes, but their JS shape depends on the IPC path:
 * an ArrayBuffer over the ipc:// custom protocol, and a plain number array over
 * the postMessage fallback (used on macOS when the CSP blocks ipc://, i.e. in
 * release builds). Accept every shape; null means "not generated yet".
 */
type ThumbnailBody = ArrayBuffer | ArrayBufferView | number[] | null;

export function toThumbnailBytes(data: ThumbnailBody | undefined): Uint8Array<ArrayBuffer> | null {
  if (!data) return null;
  const bytes =
    data instanceof ArrayBuffer
      ? new Uint8Array(data)
      : ArrayBuffer.isView(data)
        ? Uint8Array.from(new Uint8Array(data.buffer, data.byteOffset, data.byteLength))
        : Array.isArray(data)
          ? Uint8Array.from(data)
          : null;
  return bytes && bytes.byteLength > 0 ? bytes : null;
}

/**
 * Lazily load a thumbnail for a clipboard item.
 * Pass null to skip fetching.
 * Returns an object URL or null while loading.
 *
 * When the first fetch returns null (thumbnail not yet generated, e.g. async
 * file-thumbnail), retries up to 3 times with 500ms intervals. A new `revision`
 * (the item object, replaced whenever the backend reports a change) starts over.
 */
export function useThumbnail(id: string | null, revision?: unknown): string | null {
  // Pure read — no LRU promotion during render (React 19 may speculatively render)
  const [loaded, setLoaded] = useState<{ id: string; url: string } | null>(null);
  const url = id ? (thumbnailCache.get(id) ?? (loaded?.id === id ? loaded.url : null)) : null;
  const retryRef = useRef(0);

  useEffect(() => {
    if (!id) return;

    // Cache hit: promote to most-recently-used (safe in effect, post-commit)
    if (thumbnailCache.has(id)) {
      lruGet(id);
      return;
    }

    let cancelled = false;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    retryRef.current = 0;

    const fetchThumbnail = () => {
      invoke<ThumbnailBody>("get_thumbnail", { id })
        .then((data) => {
          if (cancelled) return;
          const bytes = toThumbnailBytes(data);
          if (bytes) {
            const blob = new Blob([bytes], { type: "image/png" });
            const objectUrl = URL.createObjectURL(blob);
            lruSet(id, objectUrl);
            setLoaded({ id, url: objectUrl });
          } else if (retryRef.current < 3) {
            // Thumbnail not ready yet (async generation), retry after delay
            retryRef.current += 1;
            retryTimer = setTimeout(() => {
              if (!cancelled) fetchThumbnail();
            }, 500);
          }
        })
        .catch((e) => {
          console.error("Failed to load thumbnail:", e);
        });
    };

    fetchThumbnail();

    return () => {
      cancelled = true;
      clearTimeout(retryTimer);
    };
  }, [id, revision]);

  return url;
}

// Exported for testing only
export const __test__ = { thumbnailCache, lruGet, lruSet, LRU_CAPACITY, toThumbnailBytes };

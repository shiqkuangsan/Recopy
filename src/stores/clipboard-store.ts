import { useNoteEditorStore } from "./note-editor-store";
import { create } from "zustand";
import { invoke } from "@tauri-apps/api/core";
import type { ClipboardItem, FilterType, ViewMode } from "../lib/types";
import { useSearchHistoryStore } from "./search-history-store";

const DEFAULT_PAGE_SIZE = 500;
type PanelOpenSelection = "preserve" | "latest";

interface ClipboardState {
  items: ClipboardItem[];
  loading: boolean;
  searchQuery: string;
  filterType: FilterType;
  viewMode: ViewMode;
  selectedIndex: number;
  panelShowVersion: number;
  modifierHeld: boolean;
  hasMore: boolean;
  isFetchingMore: boolean;
  dirty: boolean;

  // Actions
  setSearchQuery: (query: string) => void;
  clearSearch: () => Promise<void>;
  setFilterType: (filter: FilterType) => void;
  setViewMode: (mode: ViewMode) => void;
  setSelectedIndex: (index: number) => void;
  setModifierHeld: (held: boolean) => void;
  fetchItems: () => Promise<void>;
  searchItems: (query: string) => Promise<void>;
  deleteItem: (id: string) => Promise<void>;
  toggleFavorite: (id: string) => Promise<void>;
  updateNoteTitle: (id: string, title: string) => Promise<void>;
  refreshOnChange: () => Promise<void>;
  /** Merge one changed item into the loaded list. False: the caller must reload. */
  /** Merge one changed item; `fallback` reloads when that is not possible. */
  applyChange: (id: string, fallback?: () => Promise<void> | void) => Promise<boolean>;
  markDirty: () => void;
  fetchFavorites: () => Promise<void>;
  fetchMore: () => Promise<void>;
  onPanelShow: (selectionMode?: PanelOpenSelection) => Promise<void>;
}

interface SelectionSnapshot {
  selectedIndex: number;
  selectedItemId: string | null;
}

export const useClipboardStore = create<ClipboardState>((set, get) => {
  // Ensure only the latest in-flight query can update UI state.
  let latestRequestToken = 0;
  let changeVersion = 0;
  let refreshVersion = 0;
  let loadedScopeKey: string | null = null;
  let inFlightFirstPage: { key: string; promise: Promise<void>; owner: symbol } | null = null;
  // Serialized so that two events for one item cannot land out of order.
  let mergeQueue: Promise<unknown> = Promise.resolve();
  /** Merges on their way, each including its fallback reload. */
  const pendingChanges = new Set<Promise<boolean>>();
  const nextRequestToken = () => {
    latestRequestToken += 1;
    return latestRequestToken;
  };
  const isLatestRequest = (token: number) => token === latestRequestToken;
  const takeSelectionSnapshot = (): SelectionSnapshot => {
    const { items, selectedIndex } = get();
    return {
      selectedIndex,
      selectedItemId: items[selectedIndex]?.id ?? null,
    };
  };
  const clampSelectedIndex = (index: number, items: ClipboardItem[]) => {
    if (items.length === 0) return 0;
    return Math.max(0, Math.min(index, items.length - 1));
  };
  const resolveSelectedIndex = (
    items: ClipboardItem[],
    selectionSnapshot: SelectionSnapshot | null,
  ) => {
    if (!selectionSnapshot) return 0;

    if (selectionSnapshot.selectedItemId) {
      const matchedIndex = items.findIndex((item) => item.id === selectionSnapshot.selectedItemId);
      if (matchedIndex !== -1) return matchedIndex;
    }

    return clampSelectedIndex(selectionSnapshot.selectedIndex, items);
  };
  const applyLoadedItems = (
    items: ClipboardItem[],
    options: {
      hasMore: boolean;
      selectionSnapshot?: SelectionSnapshot | null;
      selectFirst?: boolean;
      scopeKey?: string;
      clearDirty?: boolean;
      loadedChangeVersion?: number;
      bumpPanelShowVersion?: boolean;
    },
  ) => {
    if (options.scopeKey) {
      loadedScopeKey = options.scopeKey;
    }
    set((state) => ({
      items,
      loading: false,
      hasMore: options.hasMore,
      isFetchingMore: false,
      dirty:
        options.clearDirty && options.loadedChangeVersion === changeVersion ? false : state.dirty,
      panelShowVersion: options.bumpPanelShowVersion
        ? state.panelShowVersion + 1
        : state.panelShowVersion,
      selectedIndex: options.selectFirst
        ? 0
        : options.selectionSnapshot != null
          ? resolveSelectedIndex(items, options.selectionSnapshot)
          : clampSelectedIndex(state.selectedIndex, items),
    }));
  };
  const historyScopeKey = (contentType: string | undefined) => `history:${contentType ?? "all"}`;
  const favoritesScopeKey = (contentType: string | undefined) =>
    `favorites:${contentType ?? "all"}`;
  const searchScopeKey = (query: string, contentType: string | undefined, favoritesOnly: boolean) =>
    `search:${favoritesOnly ? "pins" : "history"}:${contentType ?? "all"}:${query}`;
  const currentScopeKey = () => {
    const { filterType, searchQuery, viewMode } = get();
    const contentType: string | undefined = filterType === "all" ? undefined : filterType;
    const trimmedQuery = searchQuery.trim();
    if (trimmedQuery) {
      return searchScopeKey(trimmedQuery, contentType, viewMode === "pins");
    }
    return viewMode === "pins" ? favoritesScopeKey(contentType) : historyScopeKey(contentType);
  };
  const runFirstPageRequest = async (key: string, loader: () => Promise<void>) => {
    if (inFlightFirstPage?.key === key) {
      return inFlightFirstPage.promise;
    }

    const scope = currentScopeKey();
    const owner = Symbol();
    const promise = (async () => {
      let startedRefresh: number;
      do {
        startedRefresh = refreshVersion;
        await loader();
      } while (
        startedRefresh !== refreshVersion &&
        currentScopeKey() === scope &&
        inFlightFirstPage?.owner === owner
      );
    })().finally(() => {
      if (inFlightFirstPage?.promise === promise) {
        inFlightFirstPage = null;
      }
    });
    inFlightFirstPage = { key, promise, owner };
    return promise;
  };
  const loadHistoryPage = async (
    preserveSelection = false,
    selectFirst = false,
    bumpPanelShowVersion = false,
    clearDirty = false,
  ) => {
    const { filterType } = get();
    const contentType: string | undefined = filterType === "all" ? undefined : filterType;
    const scopeKey = historyScopeKey(contentType);
    const inFlightKey = `${scopeKey}:${preserveSelection ? "p" : "r"}:${selectFirst ? "f" : "k"}:${bumpPanelShowVersion ? "show" : "load"}`;
    return runFirstPageRequest(inFlightKey, async () => {
      const requestToken = nextRequestToken();
      const loadedChangeVersion = changeVersion;
      const selectionSnapshot = preserveSelection ? takeSelectionSnapshot() : null;
      set({ loading: true });
      try {
        const items = await invoke<ClipboardItem[]>("get_clipboard_items", {
          contentType,
          limit: DEFAULT_PAGE_SIZE,
          offset: 0,
        });
        if (!isLatestRequest(requestToken)) return;
        applyLoadedItems(items, {
          hasMore: items.length >= DEFAULT_PAGE_SIZE,
          selectionSnapshot,
          selectFirst,
          scopeKey,
          clearDirty,
          loadedChangeVersion,
          bumpPanelShowVersion,
        });
      } catch (e) {
        console.error("Failed to fetch items:", e);
        if (!isLatestRequest(requestToken)) return;
        set({ loading: false, isFetchingMore: false });
      }
    });
  };
  const loadSearchResults = async (
    query: string,
    preserveSelection = false,
    selectFirst = false,
    bumpPanelShowVersion = false,
    clearDirty = false,
  ) => {
    const { filterType, viewMode } = get();
    const contentType: string | undefined = filterType === "all" ? undefined : filterType;
    const favoritesOnly = viewMode === "pins";
    const scopeKey = searchScopeKey(query, contentType, favoritesOnly);
    const inFlightKey = `${scopeKey}:${preserveSelection ? "p" : "r"}:${selectFirst ? "f" : "k"}:${bumpPanelShowVersion ? "show" : "load"}`;
    return runFirstPageRequest(inFlightKey, async () => {
      const requestToken = nextRequestToken();
      const loadedChangeVersion = changeVersion;
      const selectionSnapshot = preserveSelection ? takeSelectionSnapshot() : null;
      set({ loading: true });
      try {
        const items = await invoke<ClipboardItem[]>("search_clipboard_items", {
          query,
          contentType,
          limit: DEFAULT_PAGE_SIZE,
          favoritesOnly,
        });
        if (!isLatestRequest(requestToken)) return;
        useSearchHistoryStore.getState().executed(query);
        applyLoadedItems(items, {
          hasMore: false,
          selectionSnapshot,
          selectFirst,
          scopeKey,
          clearDirty,
          loadedChangeVersion,
          bumpPanelShowVersion,
        });
      } catch (e) {
        console.error("Failed to search items:", e);
        if (!isLatestRequest(requestToken)) return;
        set({ loading: false, isFetchingMore: false });
      }
    });
  };
  const loadFavoritesPage = async (
    preserveSelection = false,
    selectFirst = false,
    bumpPanelShowVersion = false,
    clearDirty = false,
  ) => {
    const { filterType } = get();
    const contentType: string | undefined = filterType === "all" ? undefined : filterType;
    const scopeKey = favoritesScopeKey(contentType);
    const inFlightKey = `${scopeKey}:${preserveSelection ? "p" : "r"}:${selectFirst ? "f" : "k"}:${bumpPanelShowVersion ? "show" : "load"}`;
    return runFirstPageRequest(inFlightKey, async () => {
      const requestToken = nextRequestToken();
      const loadedChangeVersion = changeVersion;
      const selectionSnapshot = preserveSelection ? takeSelectionSnapshot() : null;
      set({ loading: true });
      try {
        const items = await invoke<ClipboardItem[]>("get_favorited_items", {
          contentType,
          limit: DEFAULT_PAGE_SIZE,
          offset: 0,
        });
        if (!isLatestRequest(requestToken)) return;
        applyLoadedItems(items, {
          hasMore: false,
          selectionSnapshot,
          selectFirst,
          scopeKey,
          clearDirty,
          loadedChangeVersion,
          bumpPanelShowVersion,
        });
      } catch (e) {
        console.error("Failed to fetch favorites:", e);
        if (!isLatestRequest(requestToken)) return;
        set({ loading: false, isFetchingMore: false });
      }
    });
  };

  /** Only plain history has an order the client can reproduce for a single row. */
  const canMergeChange = () => {
    const { dirty, viewMode, searchQuery } = get();
    return (
      !dirty &&
      viewMode === "history" &&
      !searchQuery.trim() &&
      !inFlightFirstPage &&
      loadedScopeKey === currentScopeKey()
    );
  };
  /** The image filter also lists image files, like the backend's. */
  const matchesFilter = (item: ClipboardItem, filter: FilterType) =>
    filter === "all" ||
    filter === item.content_type ||
    (filter === "image" && item.content_type === "file" && item.file_kind === "image");
  /**
   * Place the row where `ORDER BY updated_at DESC, id DESC` would; null removes it.
   * Returns false when only a reload can tell where it belongs.
   */
  const mergeItem = (id: string, item: ClipboardItem | null) => {
    const loaded = get().items.find((existing) => existing.id === id);
    // The system clock went back: the row may now sort among rows that are not loaded.
    if (item && loaded && get().hasMore && item.updated_at < loaded.updated_at) return false;
    // A page on its way may have been read before this row existed, and would then hide it.
    const last = get().items[get().items.length - 1];
    if (item && !loaded && last && get().hasMore && get().isFetchingMore) {
      const afterLast =
        item.updated_at < last.updated_at ||
        (item.updated_at === last.updated_at && item.id < last.id);
      if (afterLast) return false;
    }
    const selectionSnapshot = takeSelectionSnapshot();
    set((state) => {
      const rest = state.items.filter((existing) => existing.id !== id);
      let items = rest;
      let hasMore = state.hasMore;
      if (item && matchesFilter(item, state.filterType)) {
        const index = rest.findIndex(
          (other) =>
            other.updated_at < item.updated_at ||
            (other.updated_at === item.updated_at && other.id < item.id),
        );
        if (index !== -1) {
          items = [...rest.slice(0, index), item, ...rest.slice(index)];
        } else if (!hasMore || loaded) {
          // Nothing left to load, or it already was the last loaded row.
          items = [...rest, item];
        }
        // else: it belongs to a page that is not loaded yet.
      }
      // A long session must not grow the list with every copy.
      // A page on its way continues from the current last row, so that one has to stay.
      const limit = Math.max(DEFAULT_PAGE_SIZE, state.items.length);
      if (items.length > limit && !state.isFetchingMore) {
        items = items.slice(0, limit);
        hasMore = true;
      }
      return { items, hasMore, selectedIndex: resolveSelectedIndex(items, selectionSnapshot) };
    });
    return true;
  };
  const syncItem = (id: string) => get().applyChange(id, get().refreshOnChange);

  return {
    items: [],
    loading: false,
    searchQuery: "",
    filterType: "all",
    viewMode: "history",
    selectedIndex: 0,
    panelShowVersion: 0,
    modifierHeld: false,
    hasMore: true,
    isFetchingMore: false,
    dirty: true,

    setSearchQuery: (query: string) => {
      if (query !== get().searchQuery) {
        nextRequestToken();
        inFlightFirstPage = null;
        useSearchHistoryStore.getState().begin(query);
      }
      set({ searchQuery: query, selectedIndex: 0 });
    },

    clearSearch: async () => {
      useSearchHistoryStore.getState().finish();
      get().setSearchQuery("");
      loadedScopeKey = null;
      set({ items: [], selectedIndex: 0, dirty: true });
      await get().onPanelShow("latest");
    },

    setFilterType: (filter: FilterType) => {
      loadedScopeKey = null;
      set({ filterType: filter, selectedIndex: 0, items: [] });
      const { searchQuery, viewMode } = get();
      if (searchQuery.trim()) {
        void get().searchItems(searchQuery.trim());
      } else if (viewMode === "pins") {
        void get().fetchFavorites();
      } else {
        void get().fetchItems();
      }
    },

    setViewMode: (mode: ViewMode) => {
      loadedScopeKey = null;
      set({ viewMode: mode, selectedIndex: 0 });
      const trimmedQuery = get().searchQuery.trim();
      if (trimmedQuery) {
        get().searchItems(trimmedQuery);
      } else if (mode === "history") {
        get().fetchItems();
      } else if (mode === "pins") {
        get().fetchFavorites();
      }
    },

    setSelectedIndex: (index: number) => set({ selectedIndex: index }),
    setModifierHeld: (held: boolean) => set({ modifierHeld: held }),

    fetchItems: async () => loadHistoryPage(false, false, false, true),

    searchItems: async (query: string) => loadSearchResults(query, false, false, false, true),

    deleteItem: async (id: string) => {
      try {
        await invoke("delete_clipboard_item", { id });
        // Bump token so any in-flight fetch won't resurrect the deleted item.
        // Dropping one leaves the list stale; otherwise it is exact without a reload.
        const droppedRequest = inFlightFirstPage !== null;
        nextRequestToken();
        inFlightFirstPage = null;
        changeVersion += 1;
        set((state) => {
          const items = state.items.filter((item) => item.id !== id);
          return {
            items,
            selectedIndex: clampSelectedIndex(state.selectedIndex, items),
            loading: false,
            isFetchingMore: false,
            // Search and pins cannot page, so a full list needs a reload to fill the gap.
            dirty:
              state.dirty ||
              droppedRequest ||
              ((state.viewMode === "pins" || state.searchQuery.trim() !== "") &&
                state.items.length >= DEFAULT_PAGE_SIZE),
          };
        });
      } catch (e) {
        console.error("Failed to delete item:", e);
      }
    },

    toggleFavorite: async (id: string) => {
      try {
        const item = get().items.find((item) => item.id === id);
        const favorited = await invoke<boolean>("toggle_favorite", { id });
        if (favorited) useNoteEditorStore.getState().offer({ id, note_title: item?.note_title });
        else if (useNoteEditorStore.getState().prompt?.id === id)
          useNoteEditorStore.getState().dismissPrompt();
        await syncItem(id);
      } catch (e) {
        console.error("Failed to toggle favorite:", e);
      }
    },

    updateNoteTitle: async (id, title) => {
      const noteTitle = await invoke<string>("set_note_title", { id, title });
      // Invalidate reads started before the mutation so old metadata cannot reappear.
      const droppedRequest = inFlightFirstPage !== null;
      nextRequestToken();
      inFlightFirstPage = null;
      set((state) => ({
        isFetchingMore: false,
        dirty: state.dirty || droppedRequest,
        items: state.items.map((item) =>
          item.id === id ? { ...item, note_title: noteTitle } : item,
        ),
      }));
      await syncItem(id);
    },

    refreshOnChange: async () => {
      changeVersion += 1;
      refreshVersion += 1;
      set({ dirty: true });
      const { searchQuery, viewMode } = get();
      if (searchQuery.trim()) {
        await loadSearchResults(searchQuery.trim(), true, false, false, true);
      } else if (viewMode === "pins") {
        await loadFavoritesPage(true, false, false, true);
      } else {
        await loadHistoryPage(true, false, false, true);
      }
    },

    applyChange: async (id, fallback) => {
      const merge = async () => {
        if (!canMergeChange()) return false;
        const requestToken = latestRequestToken;
        try {
          const item = await invoke<ClipboardItem | null>("get_clipboard_item", { id });
          // A reload or a scope switch started meanwhile and may predate this change.
          if (!isLatestRequest(requestToken) || !canMergeChange()) return false;
          return mergeItem(id, item);
        } catch (e) {
          console.error("Failed to load changed item:", e);
          return false;
        }
      };
      const merged = mergeQueue.then(merge);
      mergeQueue = merged;
      const change = merged.then(async (ok) => {
        if (!ok) await fallback?.();
        return ok;
      });
      pendingChanges.add(change);
      try {
        return await change;
      } finally {
        pendingChanges.delete(change);
      }
    },

    markDirty: () => {
      changeVersion += 1;
      set({ dirty: true });
    },

    fetchFavorites: async () => loadFavoritesPage(false, false, false, true),

    fetchMore: async () => {
      const { viewMode, searchQuery, hasMore, isFetchingMore, items } = get();
      // Only fetch more for history mode without search
      if (viewMode !== "history" || searchQuery.trim() !== "" || !hasMore || isFetchingMore) return;

      const requestToken = latestRequestToken; // capture current generation (don't increment!)
      set({ isFetchingMore: true });
      try {
        const { filterType } = get();
        const contentType: string | undefined = filterType === "all" ? undefined : filterType;
        const newItems = await invoke<ClipboardItem[]>("get_clipboard_items", {
          contentType,
          limit: DEFAULT_PAGE_SIZE,
          offset: items.length,
        });
        if (!isLatestRequest(requestToken)) return; // stale response, discard

        // Deduplicate by id
        const existingIds = new Set(get().items.map((i) => i.id));
        const uniqueNewItems = newItems.filter((i) => !existingIds.has(i.id));

        set((state) => ({
          items: [...state.items, ...uniqueNewItems],
          hasMore: newItems.length >= DEFAULT_PAGE_SIZE,
          isFetchingMore: false,
        }));
      } catch (e) {
        console.error("Failed to fetch more items:", e);
        if (!isLatestRequest(requestToken)) return;
        set({ isFetchingMore: false });
      }
    },

    onPanelShow: async (selectionMode = "preserve") => {
      // Preserve current list scope. Selection can either keep the previous item or reset to latest.
      const preserveSelection = selectionMode !== "latest";
      const selectFirst = selectionMode === "latest";
      // "Latest" must see a clip whose merge, or reload instead of it, is still on its way.
      if (pendingChanges.size > 0) await Promise.allSettled(pendingChanges);
      // Read after the wait: the user may have searched or switched views meanwhile.
      const { searchQuery, viewMode } = get();
      const needsRefresh =
        get().dirty || get().items.length === 0 || loadedScopeKey !== currentScopeKey();

      if (!needsRefresh) {
        set((state) => ({
          panelShowVersion: state.panelShowVersion + 1,
          selectedIndex: selectFirst ? 0 : state.selectedIndex,
        }));
        return;
      }

      if (searchQuery.trim()) {
        await loadSearchResults(searchQuery.trim(), preserveSelection, selectFirst, true, true);
      } else if (viewMode === "pins") {
        await loadFavoritesPage(preserveSelection, selectFirst, true, true);
      } else {
        await loadHistoryPage(preserveSelection, selectFirst, true, true);
      }
    },
  };
});

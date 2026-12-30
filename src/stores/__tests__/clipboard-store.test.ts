import { describe, it, expect, vi, beforeEach } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { useClipboardStore } from "../clipboard-store";
import type { ClipboardItem } from "../../lib/types";

const mockedInvoke = vi.mocked(invoke);

const mockItem = (overrides: Partial<ClipboardItem> = {}): ClipboardItem => ({
  id: "test-id-1",
  content_type: "plain_text",
  plain_text: "Hello World",
  source_app: "com.test",
  source_app_name: "TestApp",
  content_size: 11,
  content_hash: "abc123",
  is_favorited: false,
  created_at: "2026-02-23 10:00:00",
  updated_at: "2026-02-23 10:00:00",
  ...overrides,
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

describe("useClipboardStore", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    // Reset store state
    useClipboardStore.setState({
      items: [],
      loading: false,
      searchQuery: "",
      filterType: "all",
      viewMode: "history",
      selectedIndex: 0,
      panelShowVersion: 0,
      hasMore: true,
      isFetchingMore: false,
      dirty: true,
    });
  });

  it("does not restart a coalesced refresh after deletion", async () => {
    const pending = deferred<ClipboardItem[]>();
    mockedInvoke.mockReturnValueOnce(pending.promise).mockResolvedValueOnce(null);
    const first = useClipboardStore.getState().refreshOnChange();
    const second = useClipboardStore.getState().refreshOnChange();
    await useClipboardStore.getState().deleteItem("test-id-1");
    pending.resolve([mockItem()]);
    await Promise.all([first, second]);
    expect(mockedInvoke).toHaveBeenCalledTimes(2);
    expect(useClipboardStore.getState().items).toEqual([]);
    expect(useClipboardStore.getState().loading).toBe(false);
  });

  it("does not restart a superseded panel-open request after a newer refresh", async () => {
    const old = deferred<ClipboardItem[]>();
    const fresh = deferred<ClipboardItem[]>();
    mockedInvoke.mockReturnValueOnce(old.promise).mockReturnValueOnce(fresh.promise);
    const opening = useClipboardStore.getState().onPanelShow("latest");
    const refreshing = useClipboardStore.getState().refreshOnChange();
    old.resolve([mockItem({ id: "old" })]);
    await opening;
    expect(mockedInvoke).toHaveBeenCalledTimes(2);
    fresh.resolve([mockItem({ id: "fresh" })]);
    await refreshing;
    expect(useClipboardStore.getState().items[0].id).toBe("fresh");
  });

  it("coalesces changes during a refresh into one trailing query", async () => {
    const first = deferred<ClipboardItem[]>();
    mockedInvoke
      .mockReturnValueOnce(first.promise)
      .mockResolvedValueOnce([mockItem({ id: "new" })]);
    const request = useClipboardStore.getState().refreshOnChange();
    const repeated = useClipboardStore.getState().refreshOnChange();
    const repeatedAgain = useClipboardStore.getState().refreshOnChange();
    expect(mockedInvoke).toHaveBeenCalledTimes(1);
    first.resolve([mockItem()]);
    await Promise.all([request, repeated, repeatedAgain]);
    expect(mockedInvoke).toHaveBeenCalledTimes(2);
    expect(useClipboardStore.getState().items[0].id).toBe("new");
    expect(useClipboardStore.getState().dirty).toBe(false);
  });

  it("keeps a dirty event that arrives after a query started", async () => {
    const pending = deferred<ClipboardItem[]>();
    mockedInvoke.mockReturnValueOnce(pending.promise);
    const request = useClipboardStore.getState().fetchItems();
    useClipboardStore.getState().markDirty();
    pending.resolve([mockItem()]);
    await request;
    expect(useClipboardStore.getState().dirty).toBe(true);
  });

  it("clears pending loading flags when deletion invalidates an older request", async () => {
    const pending = deferred<ClipboardItem[]>();
    mockedInvoke.mockReturnValueOnce(pending.promise).mockResolvedValueOnce(null);
    const request = useClipboardStore.getState().fetchItems();
    await useClipboardStore.getState().deleteItem("test-id-1");
    pending.resolve([mockItem()]);
    await request;
    expect(useClipboardStore.getState().items).toEqual([]);
    expect(useClipboardStore.getState().loading).toBe(false);
    expect(useClipboardStore.getState().isFetchingMore).toBe(false);
  });

  it("preserves the search scope when refreshing or reopening pins", async () => {
    useClipboardStore.setState({ viewMode: "pins", searchQuery: "needle" });
    mockedInvoke.mockResolvedValue([]);
    await useClipboardStore.getState().refreshOnChange();
    await useClipboardStore.getState().onPanelShow();
    expect(mockedInvoke.mock.calls.every(([cmd]) => cmd === "search_clipboard_items")).toBe(true);
    expect(mockedInvoke).toHaveBeenCalledWith(
      "search_clipboard_items",
      expect.objectContaining({ query: "needle", favoritesOnly: true }),
    );
  });

  it("should have correct initial state", () => {
    const state = useClipboardStore.getState();
    expect(state.items).toEqual([]);
    expect(state.loading).toBe(false);
    expect(state.searchQuery).toBe("");
    expect(state.filterType).toBe("all");
    expect(state.viewMode).toBe("history");
    expect(state.selectedIndex).toBe(0);
    expect(state.hasMore).toBe(true);
    expect(state.isFetchingMore).toBe(false);
    expect(state.dirty).toBe(true);
  });

  it("should fetch items and update state", async () => {
    const items = [mockItem(), mockItem({ id: "test-id-2", plain_text: "Second" })];
    mockedInvoke.mockResolvedValueOnce(items);

    await useClipboardStore.getState().fetchItems();

    expect(mockedInvoke).toHaveBeenCalledWith("get_clipboard_items", {
      contentType: undefined,
      limit: 500,
      offset: 0,
    });
    expect(useClipboardStore.getState().items).toEqual(items);
    expect(useClipboardStore.getState().loading).toBe(false);
  });

  it("should fetch items with type filter", async () => {
    mockedInvoke.mockResolvedValueOnce([]);
    useClipboardStore.setState({ filterType: "image" });

    await useClipboardStore.getState().fetchItems();

    expect(mockedInvoke).toHaveBeenCalledWith("get_clipboard_items", {
      contentType: "image",
      limit: 500,
      offset: 0,
    });
  });

  it("should search items", async () => {
    const items = [mockItem()];
    mockedInvoke.mockResolvedValueOnce(items);

    await useClipboardStore.getState().searchItems("Hello");

    expect(mockedInvoke).toHaveBeenCalledWith("search_clipboard_items", {
      query: "Hello",
      contentType: undefined,
      limit: 500,
      favoritesOnly: false,
    });
    expect(useClipboardStore.getState().items).toEqual(items);
  });

  it("should delete item and remove from state", async () => {
    const items = [mockItem(), mockItem({ id: "test-id-2" })];
    useClipboardStore.setState({ items });
    mockedInvoke.mockResolvedValueOnce(undefined);

    await useClipboardStore.getState().deleteItem("test-id-1");

    expect(mockedInvoke).toHaveBeenCalledWith("delete_clipboard_item", {
      id: "test-id-1",
    });
    expect(useClipboardStore.getState().items).toHaveLength(1);
    expect(useClipboardStore.getState().items[0].id).toBe("test-id-2");
  });

  it("should set search query and reset selected index", () => {
    useClipboardStore.setState({ selectedIndex: 5 });
    useClipboardStore.getState().setSearchQuery("test");

    expect(useClipboardStore.getState().searchQuery).toBe("test");
    expect(useClipboardStore.getState().selectedIndex).toBe(0);
  });

  it("should change view mode", () => {
    mockedInvoke.mockResolvedValueOnce([]);
    useClipboardStore.getState().setViewMode("pins");
    expect(useClipboardStore.getState().viewMode).toBe("pins");
    expect(useClipboardStore.getState().selectedIndex).toBe(0);
  });

  it("should preserve view mode and refresh data on panel show", async () => {
    // When in pins mode, onPanelShow should fetch favorites (not reset to history)
    const pinItems = [mockItem({ id: "pin-1", is_favorited: true })];
    mockedInvoke.mockResolvedValueOnce(pinItems);
    useClipboardStore.setState({ viewMode: "pins", selectedIndex: 5 });

    await useClipboardStore.getState().onPanelShow();

    expect(useClipboardStore.getState().viewMode).toBe("pins");
    expect(useClipboardStore.getState().items).toEqual(pinItems);
    expect(mockedInvoke).toHaveBeenCalledWith("get_favorited_items", {
      contentType: undefined,
      limit: 500,
      offset: 0,
    });
  });

  it("should preserve selected item identity on panel show when newer items prepend", async () => {
    const oldItems = [
      mockItem({ id: "old-a", plain_text: "old-a" }),
      mockItem({ id: "old-b", plain_text: "old-b" }),
      mockItem({ id: "old-c", plain_text: "old-c" }),
    ];
    const refreshedItems = [mockItem({ id: "new-top", plain_text: "new-top" }), ...oldItems];
    mockedInvoke.mockResolvedValueOnce(refreshedItems);
    useClipboardStore.setState({
      items: oldItems,
      selectedIndex: 1,
      viewMode: "history",
      searchQuery: "",
    });

    await useClipboardStore.getState().onPanelShow();

    expect(useClipboardStore.getState().selectedIndex).toBe(2);
    expect(useClipboardStore.getState().items[useClipboardStore.getState().selectedIndex]?.id).toBe(
      "old-b",
    );
  });

  it("should select the latest item on panel show when configured", async () => {
    const oldItems = [
      mockItem({ id: "old-a", plain_text: "old-a" }),
      mockItem({ id: "old-b", plain_text: "old-b" }),
      mockItem({ id: "old-c", plain_text: "old-c" }),
    ];
    const refreshedItems = [mockItem({ id: "new-top", plain_text: "new-top" }), ...oldItems];
    mockedInvoke.mockResolvedValueOnce(refreshedItems);
    useClipboardStore.setState({
      items: oldItems,
      selectedIndex: 1,
      viewMode: "history",
      searchQuery: "",
    });

    await useClipboardStore.getState().onPanelShow("latest");

    expect(useClipboardStore.getState().selectedIndex).toBe(0);
    expect(useClipboardStore.getState().items[0]?.id).toBe("new-top");
  });

  it("should reuse the loaded panel scope when it is not dirty", async () => {
    const items = [mockItem({ id: "loaded-1" })];
    mockedInvoke.mockResolvedValueOnce(items);

    await useClipboardStore.getState().fetchItems();
    await useClipboardStore.getState().onPanelShow();

    expect(mockedInvoke).toHaveBeenCalledTimes(1);
    expect(useClipboardStore.getState().panelShowVersion).toBe(1);
  });

  it("should refresh the loaded panel scope after it is marked dirty", async () => {
    const firstItems = [mockItem({ id: "loaded-1" })];
    const refreshedItems = [mockItem({ id: "loaded-2" })];
    mockedInvoke.mockResolvedValueOnce(firstItems).mockResolvedValueOnce(refreshedItems);

    await useClipboardStore.getState().fetchItems();
    useClipboardStore.getState().markDirty();
    await useClipboardStore.getState().onPanelShow();

    expect(mockedInvoke).toHaveBeenCalledTimes(2);
    expect(useClipboardStore.getState().items).toEqual(refreshedItems);
    expect(useClipboardStore.getState().dirty).toBe(false);
  });

  it("should ignore stale results from older requests", async () => {
    const historyDeferred = deferred<ClipboardItem[]>();
    const pinsDeferred = deferred<ClipboardItem[]>();

    mockedInvoke.mockImplementation((cmd) => {
      if (cmd === "get_clipboard_items") {
        return historyDeferred.promise;
      }
      if (cmd === "get_favorited_items") {
        return pinsDeferred.promise;
      }
      return Promise.resolve([]);
    });

    const historyPromise = useClipboardStore.getState().fetchItems();
    const pinsPromise = useClipboardStore.getState().fetchFavorites();

    const pinItems = [mockItem({ id: "pin-1", is_favorited: true })];
    pinsDeferred.resolve(pinItems);
    await pinsPromise;

    expect(useClipboardStore.getState().items).toEqual(pinItems);
    expect(useClipboardStore.getState().loading).toBe(false);

    const historyItems = [mockItem({ id: "history-late" })];
    historyDeferred.resolve(historyItems);
    await historyPromise;

    expect(useClipboardStore.getState().items).toEqual(pinItems);
  });

  describe("hasMore state", () => {
    it("should set hasMore true when fetchItems returns full page", async () => {
      const fullPage = Array.from({ length: 500 }, (_, i) => mockItem({ id: `item-${i}` }));
      mockedInvoke.mockResolvedValueOnce(fullPage);

      await useClipboardStore.getState().fetchItems();

      expect(useClipboardStore.getState().hasMore).toBe(true);
    });

    it("should set hasMore false when fetchItems returns partial page", async () => {
      const partialPage = [mockItem({ id: "item-1" }), mockItem({ id: "item-2" })];
      mockedInvoke.mockResolvedValueOnce(partialPage);

      await useClipboardStore.getState().fetchItems();

      expect(useClipboardStore.getState().hasMore).toBe(false);
    });

    it("should set hasMore false for search results", async () => {
      mockedInvoke.mockResolvedValueOnce(
        Array.from({ length: 500 }, (_, i) => mockItem({ id: `item-${i}` })),
      );

      await useClipboardStore.getState().searchItems("test");

      expect(useClipboardStore.getState().hasMore).toBe(false);
    });

    it("should set hasMore based on page size for fetchFavorites", async () => {
      mockedInvoke.mockResolvedValueOnce([mockItem({ id: "fav-1" })]);

      await useClipboardStore.getState().fetchFavorites();

      expect(useClipboardStore.getState().hasMore).toBe(false);
    });
  });

  describe("fetchMore", () => {
    it("should append data to existing items", async () => {
      // Setup: first page already loaded
      const firstPage = Array.from({ length: 500 }, (_, i) => mockItem({ id: `item-${i}` }));
      mockedInvoke.mockResolvedValueOnce(firstPage);
      await useClipboardStore.getState().fetchItems();

      // fetchMore: returns second page
      const secondPage = Array.from({ length: 100 }, (_, i) => mockItem({ id: `item-${500 + i}` }));
      mockedInvoke.mockResolvedValueOnce(secondPage);
      await useClipboardStore.getState().fetchMore();

      expect(useClipboardStore.getState().items).toHaveLength(600);
      expect(useClipboardStore.getState().items[500].id).toBe("item-500");
      expect(useClipboardStore.getState().hasMore).toBe(false);
      expect(useClipboardStore.getState().isFetchingMore).toBe(false);
    });

    it("should deduplicate items by id", async () => {
      // Setup: items already loaded
      const existingItems = [mockItem({ id: "item-1" }), mockItem({ id: "item-2" })];
      useClipboardStore.setState({ items: existingItems, hasMore: true });

      // fetchMore returns one duplicate and one new
      const newItems = [mockItem({ id: "item-2" }), mockItem({ id: "item-3" })];
      mockedInvoke.mockResolvedValueOnce(newItems);
      await useClipboardStore.getState().fetchMore();

      const items = useClipboardStore.getState().items;
      expect(items).toHaveLength(3);
      expect(items.map((i) => i.id)).toEqual(["item-1", "item-2", "item-3"]);
    });

    it("should set hasMore false when returned items < page size", async () => {
      useClipboardStore.setState({ items: [mockItem({ id: "item-1" })], hasMore: true });

      mockedInvoke.mockResolvedValueOnce([mockItem({ id: "item-2" })]);
      await useClipboardStore.getState().fetchMore();

      expect(useClipboardStore.getState().hasMore).toBe(false);
    });

    it("should do nothing when hasMore is false", async () => {
      useClipboardStore.setState({ items: [mockItem()], hasMore: false });

      await useClipboardStore.getState().fetchMore();

      expect(mockedInvoke).not.toHaveBeenCalled();
    });

    it("should do nothing when isFetchingMore is true", async () => {
      useClipboardStore.setState({
        items: [mockItem()],
        hasMore: true,
        isFetchingMore: true,
      });

      await useClipboardStore.getState().fetchMore();

      expect(mockedInvoke).not.toHaveBeenCalled();
    });

    it("should do nothing in pins mode", async () => {
      useClipboardStore.setState({
        items: [mockItem()],
        hasMore: true,
        viewMode: "pins",
      });

      await useClipboardStore.getState().fetchMore();

      expect(mockedInvoke).not.toHaveBeenCalled();
    });

    it("should do nothing when search query is active", async () => {
      useClipboardStore.setState({
        items: [mockItem()],
        hasMore: true,
        searchQuery: "hello",
      });

      await useClipboardStore.getState().fetchMore();

      expect(mockedInvoke).not.toHaveBeenCalled();
    });

    it("should pass correct offset based on current items length", async () => {
      const existingItems = Array.from({ length: 500 }, (_, i) => mockItem({ id: `item-${i}` }));
      useClipboardStore.setState({ items: existingItems, hasMore: true });

      mockedInvoke.mockResolvedValueOnce([]);
      await useClipboardStore.getState().fetchMore();

      expect(mockedInvoke).toHaveBeenCalledWith("get_clipboard_items", {
        contentType: undefined,
        limit: 500,
        offset: 500,
      });
    });

    it("should pass content type filter", async () => {
      useClipboardStore.setState({
        items: [mockItem()],
        hasMore: true,
        filterType: "image",
      });

      mockedInvoke.mockResolvedValueOnce([]);
      await useClipboardStore.getState().fetchMore();

      expect(mockedInvoke).toHaveBeenCalledWith("get_clipboard_items", {
        contentType: "image",
        limit: 500,
        offset: 1,
      });
    });

    it("should discard stale fetchMore response when generation changes", async () => {
      // Setup: first page loaded
      const existingItems = [mockItem({ id: "item-1" })];
      useClipboardStore.setState({ items: existingItems, hasMore: true });

      // Start fetchMore (returns deferred promise)
      const fetchMoreDeferred = deferred<ClipboardItem[]>();
      mockedInvoke.mockImplementationOnce(() => fetchMoreDeferred.promise);
      const fetchMorePromise = useClipboardStore.getState().fetchMore();

      // Meanwhile, a full refresh happens (bumps generation)
      const freshItems = [mockItem({ id: "fresh-1" })];
      mockedInvoke.mockResolvedValueOnce(freshItems);
      await useClipboardStore.getState().fetchItems();

      expect(useClipboardStore.getState().items).toEqual(freshItems);

      // Now fetchMore resolves with stale data — should be discarded
      fetchMoreDeferred.resolve([mockItem({ id: "stale-more-1" })]);
      await fetchMorePromise;

      // Items should still be the fresh ones, not contaminated by stale fetchMore
      expect(useClipboardStore.getState().items).toEqual(freshItems);
    });

    it("should reset isFetchingMore on error", async () => {
      useClipboardStore.setState({ items: [mockItem()], hasMore: true });

      mockedInvoke.mockRejectedValueOnce(new Error("network error"));
      await useClipboardStore.getState().fetchMore();

      expect(useClipboardStore.getState().isFetchingMore).toBe(false);
    });
  });

  describe("setFilterType", () => {
    it("should call fetchItems when viewMode is history and no search query", async () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ viewMode: "history", searchQuery: "" });

      useClipboardStore.getState().setFilterType("image");

      expect(useClipboardStore.getState().filterType).toBe("image");
      expect(mockedInvoke).toHaveBeenCalledWith("get_clipboard_items", {
        contentType: "image",
        limit: 500,
        offset: 0,
      });
    });

    it("should call searchItems when viewMode is history and search query exists", async () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ viewMode: "history", searchQuery: "hello" });

      useClipboardStore.getState().setFilterType("plain_text");

      expect(mockedInvoke).toHaveBeenCalledWith("search_clipboard_items", {
        query: "hello",
        contentType: "plain_text",
        limit: 500,
        favoritesOnly: false,
      });
    });

    it("should call fetchFavorites when viewMode is pins", async () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ viewMode: "pins", searchQuery: "" });

      useClipboardStore.getState().setFilterType("image");

      expect(mockedInvoke).toHaveBeenCalledWith("get_favorited_items", {
        contentType: "image",
        limit: 500,
        offset: 0,
      });
    });

    it("should clear items and reset selectedIndex", () => {
      useClipboardStore.setState({
        items: [mockItem()],
        selectedIndex: 3,
      });
      mockedInvoke.mockResolvedValueOnce([]);

      useClipboardStore.getState().setFilterType("file");

      expect(useClipboardStore.getState().items).toEqual([]);
      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });
  });

  describe("setViewMode", () => {
    it("should call fetchItems when switching to history without search query", async () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ viewMode: "pins", searchQuery: "" });

      useClipboardStore.getState().setViewMode("history");

      expect(useClipboardStore.getState().viewMode).toBe("history");
      expect(mockedInvoke).toHaveBeenCalledWith("get_clipboard_items", {
        contentType: undefined,
        limit: 500,
        offset: 0,
      });
    });

    it("should call searchItems with current query when switching to history with search query", async () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ viewMode: "pins", searchQuery: "test" });

      useClipboardStore.getState().setViewMode("history");

      expect(mockedInvoke).toHaveBeenCalledWith("search_clipboard_items", {
        query: "test",
        contentType: undefined,
        limit: 500,
        favoritesOnly: false,
      });
    });

    it("should call fetchFavorites when switching to pins without search query", async () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ viewMode: "history", searchQuery: "" });

      useClipboardStore.getState().setViewMode("pins");

      expect(useClipboardStore.getState().viewMode).toBe("pins");
      expect(mockedInvoke).toHaveBeenCalledWith("get_favorited_items", {
        contentType: undefined,
        limit: 500,
        offset: 0,
      });
    });

    it("should call searchItems with favoritesOnly when switching to pins with search query", async () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ viewMode: "history", searchQuery: "query" });

      useClipboardStore.getState().setViewMode("pins");

      expect(mockedInvoke).toHaveBeenCalledWith("search_clipboard_items", {
        query: "query",
        contentType: undefined,
        limit: 500,
        favoritesOnly: true,
      });
    });

    it("should reset selectedIndex", () => {
      useClipboardStore.setState({ selectedIndex: 5 });
      mockedInvoke.mockResolvedValueOnce([]);

      useClipboardStore.getState().setViewMode("pins");

      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });
  });

  describe("refreshOnChange", () => {
    it("should call fetchFavorites when viewMode is pins", async () => {
      const favItems = [mockItem({ id: "fav-1", is_favorited: true })];
      mockedInvoke.mockResolvedValueOnce(favItems);
      useClipboardStore.setState({ viewMode: "pins", searchQuery: "" });

      await useClipboardStore.getState().refreshOnChange();

      expect(mockedInvoke).toHaveBeenCalledWith("get_favorited_items", {
        contentType: undefined,
        limit: 500,
        offset: 0,
      });
      expect(useClipboardStore.getState().items).toEqual(favItems);
    });

    it("should call fetchItems when viewMode is history and no search query", async () => {
      const items = [mockItem()];
      mockedInvoke.mockResolvedValueOnce(items);
      useClipboardStore.setState({ viewMode: "history", searchQuery: "" });

      await useClipboardStore.getState().refreshOnChange();

      expect(mockedInvoke).toHaveBeenCalledWith("get_clipboard_items", {
        contentType: undefined,
        limit: 500,
        offset: 0,
      });
      expect(useClipboardStore.getState().items).toEqual(items);
    });

    it("should call searchItems when viewMode is history and search query exists", async () => {
      const items = [mockItem()];
      mockedInvoke.mockResolvedValueOnce(items);
      useClipboardStore.setState({ viewMode: "history", searchQuery: "find me" });

      await useClipboardStore.getState().refreshOnChange();

      expect(mockedInvoke).toHaveBeenCalledWith("search_clipboard_items", {
        query: "find me",
        contentType: undefined,
        limit: 500,
        favoritesOnly: false,
      });
      expect(useClipboardStore.getState().items).toEqual(items);
    });

    it("should ignore whitespace-only search query and call fetchItems", async () => {
      mockedInvoke.mockResolvedValueOnce([]);
      useClipboardStore.setState({ viewMode: "history", searchQuery: "   " });

      await useClipboardStore.getState().refreshOnChange();

      expect(mockedInvoke).toHaveBeenCalledWith("get_clipboard_items", {
        contentType: undefined,
        limit: 500,
        offset: 0,
      });
    });

    it("should preserve selected item identity when refreshed items prepend newer entries", async () => {
      const oldItems = [
        mockItem({ id: "old-a", plain_text: "old-a" }),
        mockItem({ id: "old-b", plain_text: "old-b" }),
        mockItem({ id: "old-c", plain_text: "old-c" }),
      ];
      const refreshedItems = [mockItem({ id: "new-top", plain_text: "new-top" }), ...oldItems];
      mockedInvoke.mockResolvedValueOnce(refreshedItems);
      useClipboardStore.setState({
        items: oldItems,
        selectedIndex: 1,
        viewMode: "history",
        searchQuery: "",
      });

      await useClipboardStore.getState().refreshOnChange();

      expect(useClipboardStore.getState().selectedIndex).toBe(2);
      expect(
        useClipboardStore.getState().items[useClipboardStore.getState().selectedIndex]?.id,
      ).toBe("old-b");
    });

    it("should be called by toggleFavorite after the IPC resolves", async () => {
      const favItems = [mockItem({ id: "fav-1", is_favorited: true })];
      mockedInvoke
        .mockResolvedValueOnce(undefined) // toggle_favorite
        .mockResolvedValueOnce(favItems); // refresh fetch
      useClipboardStore.setState({ viewMode: "pins", searchQuery: "" });

      await useClipboardStore.getState().toggleFavorite("fav-1");

      expect(mockedInvoke).toHaveBeenNthCalledWith(1, "toggle_favorite", { id: "fav-1" });
      expect(mockedInvoke).toHaveBeenNthCalledWith(2, "get_favorited_items", {
        contentType: undefined,
        limit: 500,
        offset: 0,
      });
      expect(useClipboardStore.getState().items).toEqual(favItems);
    });

    it("should clamp selected index when the previously selected item disappears", async () => {
      const oldItems = [
        mockItem({ id: "old-a", plain_text: "old-a" }),
        mockItem({ id: "old-b", plain_text: "old-b" }),
        mockItem({ id: "old-c", plain_text: "old-c" }),
      ];
      const refreshedItems = [mockItem({ id: "new-top", plain_text: "new-top" })];
      mockedInvoke.mockResolvedValueOnce(refreshedItems);
      useClipboardStore.setState({
        items: oldItems,
        selectedIndex: 2,
        viewMode: "history",
        searchQuery: "",
      });

      await useClipboardStore.getState().refreshOnChange();

      expect(useClipboardStore.getState().selectedIndex).toBe(0);
      expect(useClipboardStore.getState().items[0]?.id).toBe("new-top");
    });
  });

  describe("applyChange", () => {
    const at = (time: string) => `2026-02-23 ${time}`;
    const ids = () => useClipboardStore.getState().items.map((item) => item.id);
    const load = async (items: ClipboardItem[]) => {
      mockedInvoke.mockResolvedValueOnce(items);
      await useClipboardStore.getState().fetchItems();
      mockedInvoke.mockClear();
    };

    it("merges a new item with a single-row read and keeps the selected item", async () => {
      await load([
        mockItem({ id: "b", updated_at: at("10:00:02") }),
        mockItem({ id: "a", updated_at: at("10:00:01") }),
      ]);
      useClipboardStore.getState().setSelectedIndex(1);
      mockedInvoke.mockResolvedValueOnce(mockItem({ id: "c", updated_at: at("10:00:03") }));

      await expect(useClipboardStore.getState().applyChange("c")).resolves.toBe(true);

      expect(mockedInvoke.mock.calls).toEqual([["get_clipboard_item", { id: "c" }]]);
      expect(ids()).toEqual(["c", "b", "a"]);
      expect(useClipboardStore.getState().selectedIndex).toBe(2);
      expect(useClipboardStore.getState().dirty).toBe(false);
    });

    it("moves a bumped duplicate and breaks timestamp ties like the database", async () => {
      await load([
        mockItem({ id: "c", updated_at: at("10:00:03") }),
        mockItem({ id: "a", updated_at: at("10:00:01") }),
      ]);
      mockedInvoke.mockResolvedValueOnce(mockItem({ id: "a", updated_at: at("10:00:03") }));
      await useClipboardStore.getState().applyChange("a");
      expect(ids()).toEqual(["c", "a"]);
      mockedInvoke.mockResolvedValueOnce(mockItem({ id: "d", updated_at: at("10:00:03") }));
      await useClipboardStore.getState().applyChange("d");
      expect(ids()).toEqual(["d", "c", "a"]);
    });

    const fullPage = (prefix: string) =>
      Array.from({ length: 500 }, (_, i) =>
        mockItem({ id: `${prefix}${String(999 - i)}`, updated_at: at("10:00:00") }),
      );

    it("loses no row when a clip arrives while the next page is loading", async () => {
      await load(fullPage("m"));
      const page = deferred<ClipboardItem[]>();
      mockedInvoke.mockReturnValueOnce(page.promise);
      const more = useClipboardStore.getState().fetchMore();
      mockedInvoke.mockResolvedValueOnce(mockItem({ id: "new", updated_at: at("11:00:00") }));
      await useClipboardStore.getState().applyChange("new");
      page.resolve([mockItem({ id: "older", updated_at: at("09:00:00") })]);
      await more;
      expect(ids()).toHaveLength(502);
      expect(ids()).toContain("m500");
    });

    it("keeps paging after a note is saved while the next page is loading", async () => {
      await load(fullPage("m"));
      const page = deferred<ClipboardItem[]>();
      mockedInvoke.mockReturnValueOnce(page.promise);
      const more = useClipboardStore.getState().fetchMore();
      mockedInvoke
        .mockResolvedValueOnce("note")
        .mockResolvedValueOnce(
          mockItem({ id: "m999", updated_at: at("10:00:00"), note_title: "note" }),
        );
      await useClipboardStore.getState().updateNoteTitle("m999", "note");
      page.resolve([]);
      await more;
      expect(useClipboardStore.getState().isFetchingMore).toBe(false);
      expect(useClipboardStore.getState().hasMore).toBe(true);
    });

    it("keeps the last loaded row when it changes while more pages exist", async () => {
      await load(fullPage("m"));
      mockedInvoke.mockResolvedValueOnce(
        mockItem({ id: "m500", updated_at: at("10:00:00"), is_favorited: true }),
      );
      await useClipboardStore.getState().applyChange("m500");
      expect(ids()).toHaveLength(500);
      expect(ids().at(-1)).toBe("m500");
    });

    it("reloads instead of merging when the clock moved a loaded row past the page", async () => {
      await load(fullPage("m"));
      const reload = vi.fn();
      mockedInvoke.mockResolvedValueOnce(mockItem({ id: "m500", updated_at: at("08:00:00") }));
      await expect(useClipboardStore.getState().applyChange("m500", reload)).resolves.toBe(false);
      expect(reload).toHaveBeenCalledOnce();
      expect(ids().at(-1)).toBe("m500");
    });

    it("selects the latest item when its merge fails while the panel opens", async () => {
      await load([mockItem({ id: "a", updated_at: at("10:00:01") })]);
      mockedInvoke
        .mockRejectedValueOnce(new Error("busy"))
        .mockResolvedValueOnce([
          mockItem({ id: "c", updated_at: at("10:00:03") }),
          mockItem({ id: "a", updated_at: at("10:00:01") }),
        ]);
      const store = useClipboardStore.getState();
      const change = store.applyChange("c", store.refreshOnChange);
      await store.onPanelShow("latest");
      await change;
      expect(ids()).toEqual(["c", "a"]);
      expect(useClipboardStore.getState().selectedIndex).toBe(0);
    });

    it.each([
      ["pins", "", true],
      ["history", "query", true],
      ["history", "", false],
    ] as const)(
      "after deleting from a full %s list with query '%s', dirty is %s",
      async (viewMode, searchQuery, dirty) => {
        useClipboardStore.setState({
          items: fullPage("m"),
          viewMode,
          searchQuery,
          dirty: false,
        });
        mockedInvoke.mockResolvedValueOnce(undefined);
        await useClipboardStore.getState().deleteItem("m500");
        expect(useClipboardStore.getState().dirty).toBe(dirty);
      },
    );

    it("reloads when a row belongs after the page that is still loading", async () => {
      await load(fullPage("m"));
      const page = deferred<ClipboardItem[]>();
      mockedInvoke.mockReturnValueOnce(page.promise);
      const more = useClipboardStore.getState().fetchMore();
      const reload = vi.fn();
      mockedInvoke.mockResolvedValueOnce(mockItem({ id: "late", updated_at: at("08:00:00") }));
      await expect(useClipboardStore.getState().applyChange("late", reload)).resolves.toBe(false);
      expect(reload).toHaveBeenCalledOnce();
      page.resolve([]);
      await more;
    });

    it("opens with the scope chosen while it waited for a pending change", async () => {
      await load([mockItem({ id: "a" })]);
      const read = deferred<ClipboardItem | null>();
      mockedInvoke.mockReturnValueOnce(read.promise);
      const store = useClipboardStore.getState();
      const change = store.applyChange("c", store.markDirty);
      const shown = store.onPanelShow("latest");
      await vi.waitFor(() => expect(mockedInvoke).toHaveBeenCalledOnce());
      store.setSearchQuery("q2");
      mockedInvoke.mockClear();
      mockedInvoke.mockResolvedValue([mockItem({ id: "match" })]);
      read.resolve(null);
      await Promise.all([change, shown]);
      expect(mockedInvoke.mock.calls.map(([command]) => command)).toEqual([
        "search_clipboard_items",
      ]);
      expect(ids()).toEqual(["match"]);
    });

    it("removes a deleted item and leaves out other types", async () => {
      useClipboardStore.setState({ filterType: "image" });
      await load([mockItem({ id: "img", content_type: "image" })]);
      mockedInvoke.mockResolvedValueOnce(mockItem({ id: "text" }));
      await useClipboardStore.getState().applyChange("text");
      expect(ids()).toEqual(["img"]);
      mockedInvoke.mockResolvedValueOnce(null);
      await useClipboardStore.getState().applyChange("img");
      expect(ids()).toEqual([]);

      // Image files belong to the image filter as well, other files do not.
      for (const [id, file_kind] of [
        ["photo", "image"],
        ["report", "pdf"],
      ] as const) {
        const file = mockItem({ id, content_type: "file", file_kind });
        mockedInvoke.mockResolvedValueOnce(file);
        await useClipboardStore.getState().applyChange(id);
      }
      expect(ids()).toEqual(["photo"]);
    });

    it("keeps the loaded page bounded and leaves unloaded pages alone", async () => {
      const page = Array.from({ length: 500 }, (_, i) =>
        mockItem({ id: `p${String(999 - i)}`, updated_at: at("10:00:01") }),
      );
      await load(page);
      mockedInvoke.mockResolvedValueOnce(mockItem({ id: "new", updated_at: at("10:00:09") }));
      await useClipboardStore.getState().applyChange("new");
      expect(ids()).toHaveLength(500);
      expect(ids()[0]).toBe("new");
      expect(useClipboardStore.getState().hasMore).toBe(true);

      mockedInvoke.mockResolvedValueOnce(mockItem({ id: "old", updated_at: at("09:00:00") }));
      await expect(useClipboardStore.getState().applyChange("old")).resolves.toBe(true);
      expect(ids()).not.toContain("old");
    });

    it.each([
      ["a search is active", { searchQuery: "x" }],
      ["favorites are shown", { viewMode: "pins" as const }],
      ["the list is already stale", { dirty: true }],
    ])("asks for a reload when %s", async (_, state) => {
      await load([mockItem()]);
      useClipboardStore.setState(state);
      await expect(useClipboardStore.getState().applyChange("c")).resolves.toBe(false);
      expect(mockedInvoke).not.toHaveBeenCalled();
    });

    it("asks for a reload when a scope switch overtakes the read", async () => {
      await load([mockItem({ id: "a" })]);
      const pending = deferred<ClipboardItem>();
      mockedInvoke.mockReturnValueOnce(pending.promise).mockResolvedValueOnce([]);
      const change = useClipboardStore.getState().applyChange("c");
      await Promise.resolve();
      useClipboardStore.getState().setFilterType("image");
      pending.resolve(mockItem({ id: "c", updated_at: at("11:00:00") }));
      await expect(change).resolves.toBe(false);
      expect(ids()).not.toContain("c");
    });

    it("selects a clip still being merged when the panel opens on the latest item", async () => {
      await load([mockItem({ id: "a" })]);
      const pending = deferred<ClipboardItem>();
      mockedInvoke.mockReturnValueOnce(pending.promise);
      const change = useClipboardStore.getState().applyChange("c");
      const show = useClipboardStore.getState().onPanelShow("latest");
      pending.resolve(mockItem({ id: "c", updated_at: at("11:00:00") }));
      await Promise.all([change, show]);
      const { items, selectedIndex } = useClipboardStore.getState();
      expect(items[selectedIndex].id).toBe("c");
    });

    it("stays usable after a failed read", async () => {
      await load([mockItem({ id: "a" })]);
      const error = vi.spyOn(console, "error").mockImplementation(() => {});
      mockedInvoke.mockRejectedValueOnce(new Error("ipc"));
      await expect(useClipboardStore.getState().applyChange("c")).resolves.toBe(false);
      mockedInvoke.mockResolvedValueOnce(mockItem({ id: "c", updated_at: at("11:00:00") }));
      await expect(useClipboardStore.getState().applyChange("c")).resolves.toBe(true);
      expect(ids()).toEqual(["c", "a"]);
      error.mockRestore();
    });

    it("does not reload on the next open after a plain deletion", async () => {
      await load([mockItem({ id: "a" }), mockItem({ id: "b" })]);
      mockedInvoke.mockResolvedValueOnce(undefined);
      await useClipboardStore.getState().deleteItem("a");
      mockedInvoke.mockClear();
      await useClipboardStore.getState().onPanelShow();
      expect(ids()).toEqual(["b"]);
      expect(mockedInvoke).not.toHaveBeenCalled();
    });
  });
});

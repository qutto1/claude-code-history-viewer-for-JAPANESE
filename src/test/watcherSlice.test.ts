import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { create } from "zustand";
import {
  createWatcherSlice,
  type WatcherSlice,
} from "../store/slices/watcherSlice";
import type { ClaudeSession } from "../types";

const mockToastError = vi.hoisted(() => vi.fn());
vi.mock("sonner", () => ({ toast: { error: mockToastError } }));

const flushMicrotasks = async () => {
  await Promise.resolve();
  await Promise.resolve();
};

const selectedSession: ClaudeSession = {
  session_id: "session-id",
  actual_session_id: "actual-session-id",
  file_path: "/tmp/session.jsonl",
  project_name: "project",
  message_count: 1,
  first_message_time: "2026-06-13T00:00:00Z",
  last_message_time: "2026-06-13T00:00:00Z",
  last_modified: "2026-06-13T00:00:00Z",
  has_tool_use: false,
  has_errors: false,
};

type TestStore = WatcherSlice & {
  selectedSession: ClaudeSession | null;
  selectedProject: { path: string } | null;
  messages: unknown[];
  isRefreshingAllConversations: boolean;
  isLoadingMoreSessions: boolean;
  lastSessionLoad: { sessionPath: string; startedAt: number } | null;
  selectSession: ReturnType<typeof vi.fn>;
  selectProject: ReturnType<typeof vi.fn>;
  setError: ReturnType<typeof vi.fn>;
  invalidateRecentEdits: Mock;
  reloadProjectSessions: Mock;
};

const createTestStore = () =>
  create<TestStore>()((set, get) => ({
    selectedSession,
    selectedProject: null,
    messages: [],
    isRefreshingAllConversations: false,
    isLoadingMoreSessions: false,
    lastSessionLoad: null,
    selectSession: vi.fn().mockResolvedValue(undefined),
    selectProject: vi.fn().mockResolvedValue(undefined),
    invalidateRecentEdits: vi.fn(),
    reloadProjectSessions: vi.fn().mockResolvedValue(undefined),
    setError: vi.fn(),
    ...createWatcherSlice(
      set as Parameters<typeof createWatcherSlice>[0],
      get as Parameters<typeof createWatcherSlice>[1],
      undefined as never
    ),
  }));

describe("watcherSlice refresh coalescing", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-06-13T00:00:00Z"));
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("waits for a quiet period before refreshing the selected session", async () => {
    const store = createTestStore();

    void store
      .getState()
      .triggerSessionRefresh("/project", selectedSession.file_path);

    await vi.advanceTimersByTimeAsync(1499);
    await flushMicrotasks();
    expect(store.getState().selectSession).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(1);
    await flushMicrotasks();

    expect(store.getState().selectSession).toHaveBeenCalledTimes(1);
  });

  it("keeps deferring selected-session refresh until events go quiet", async () => {
    const store = createTestStore();

    void store
      .getState()
      .triggerSessionRefresh("/project", selectedSession.file_path);

    for (let i = 0; i < 15; i += 1) {
      await vi.advanceTimersByTimeAsync(1000);
      void store
        .getState()
        .triggerSessionRefresh("/project", selectedSession.file_path);
    }

    await vi.advanceTimersByTimeAsync(1499);
    await flushMicrotasks();

    expect(store.getState().selectSession).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(1);
    await flushMicrotasks();

    expect(store.getState().selectSession).toHaveBeenCalledTimes(1);
  });

  it("throttles project update markers for unrelated session events", async () => {
    const store = createTestStore();

    for (let i = 0; i < 50; i += 1) {
      void store.getState().triggerSessionRefresh("/project", `/tmp/${i}.jsonl`);
    }

    expect(store.getState().lastUpdateTime).toEqual({});

    await vi.advanceTimersByTimeAsync(249);
    expect(store.getState().lastUpdateTime).toEqual({});

    await vi.advanceTimersByTimeAsync(1);
    expect(Object.keys(store.getState().lastUpdateTime)).toEqual(["/project"]);
    expect(store.getState().selectSession).not.toHaveBeenCalled();
  });

  it("defers active-session refresh while the user is reading away from the bottom", async () => {
    const store = createTestStore();
    store.setState({ messages: [{}] });
    store.getState().setActiveSessionNearBottom(false);

    void store
      .getState()
      .triggerSessionRefresh("/project", selectedSession.file_path);

    await vi.advanceTimersByTimeAsync(10_000);
    await flushMicrotasks();

    expect(store.getState().selectSession).not.toHaveBeenCalled();
    expect(Object.keys(store.getState().lastUpdateTime)).toEqual(["/project"]);

    store.getState().setActiveSessionNearBottom(true);

    await vi.advanceTimersByTimeAsync(1499);
    await flushMicrotasks();
    expect(store.getState().selectSession).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(1);
    await flushMicrotasks();

    expect(store.getState().selectSession).toHaveBeenCalledTimes(1);
  });

  it("cancels an already scheduled refresh when the user scrolls away from the bottom", async () => {
    const store = createTestStore();
    store.setState({ messages: [{}] });

    void store
      .getState()
      .triggerSessionRefresh("/project", selectedSession.file_path);

    await vi.advanceTimersByTimeAsync(500);
    store.getState().setActiveSessionNearBottom(false);

    await vi.advanceTimersByTimeAsync(10_000);
    await flushMicrotasks();

    expect(store.getState().selectSession).not.toHaveBeenCalled();

    store.getState().setActiveSessionNearBottom(true);

    await vi.advanceTimersByTimeAsync(1499);
    await flushMicrotasks();
    expect(store.getState().selectSession).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(1);
    await flushMicrotasks();

    expect(store.getState().selectSession).toHaveBeenCalledTimes(1);
  });

  it("reports a failed refresh as a notification, not on the error screen", async () => {
    mockToastError.mockClear();
    const store = createTestStore();
    store
      .getState()
      .selectSession.mockRejectedValueOnce(new Error("load failed"));

    void store
      .getState()
      .triggerSessionRefresh("/project", selectedSession.file_path);

    await vi.advanceTimersByTimeAsync(1500);
    await flushMicrotasks();

    expect(mockToastError).toHaveBeenCalledTimes(1);
    expect(mockToastError.mock.calls[0]?.[0]).toContain("load failed");
    expect(store.getState().setError).not.toHaveBeenCalled();
  });

  it("says nothing about a session that is no longer open", async () => {
    mockToastError.mockClear();
    const store = createTestStore();
    store.getState().selectSession.mockImplementationOnce(async () => {
      store.setState({ selectedSession: null });
      throw new Error("load failed");
    });

    void store
      .getState()
      .triggerSessionRefresh("/project", selectedSession.file_path);
    await vi.advanceTimersByTimeAsync(1500);

    expect(store.getState().selectSession).toHaveBeenCalledTimes(1);
    expect(mockToastError).not.toHaveBeenCalled();
  });
});

describe("watcherSlice next to the full refresh", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-06-13T00:00:00Z"));
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  const path = selectedSession.file_path;
  const change = (store: ReturnType<typeof createTestStore>) =>
    void store.getState().triggerSessionRefresh("/project", path);
  const loadedNow = (store: ReturnType<typeof createTestStore>) =>
    store.setState({ lastSessionLoad: { sessionPath: path, startedAt: Date.now() } });

  it("does not reload again what the full refresh already read", async () => {
    const store = createTestStore();
    change(store);
    await vi.advanceTimersByTimeAsync(500);
    store.setState({ isRefreshingAllConversations: true });
    await vi.advanceTimersByTimeAsync(4000);
    expect(store.getState().selectSession).not.toHaveBeenCalled();

    loadedNow(store);
    store.setState({ isRefreshingAllConversations: false });
    await vi.advanceTimersByTimeAsync(10_000);
    expect(store.getState().selectSession).not.toHaveBeenCalled();
  });

  it("reloads once for a change reported after the full refresh read the file", async () => {
    const store = createTestStore();
    store.setState({ isRefreshingAllConversations: true });
    loadedNow(store);
    await vi.advanceTimersByTimeAsync(100);
    change(store);
    await vi.advanceTimersByTimeAsync(3000);
    expect(store.getState().selectSession).not.toHaveBeenCalled();

    store.setState({ isRefreshingAllConversations: false });
    await vi.advanceTimersByTimeAsync(10_000);
    expect(store.getState().selectSession).toHaveBeenCalledTimes(1);
  });

  it("leaves the project list to a running full refresh", async () => {
    const store = createTestStore();
    store.setState({
      selectedProject: { path: "/project" },
      isRefreshingAllConversations: true,
    });
    change(store);
    await vi.advanceTimersByTimeAsync(4000);
    expect(store.getState().reloadProjectSessions).not.toHaveBeenCalled();

    store.setState({ isRefreshingAllConversations: false });
    await vi.advanceTimersByTimeAsync(5000);
    expect(store.getState().reloadProjectSessions).toHaveBeenCalledTimes(1);
  });

  it("reloads the list at most every 5 seconds while a session is written", async () => {
    const store = createTestStore();
    store.setState({ selectedProject: { path: "/project" } });
    for (let i = 0; i < 20; i += 1) {
      change(store);
      await vi.advanceTimersByTimeAsync(500);
    }
    // At 250ms and 5250ms; the change after that waits for its turn.
    expect(store.getState().reloadProjectSessions).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(5000);
    expect(store.getState().reloadProjectSessions).toHaveBeenCalledTimes(3);
  });

  it("never runs two reloads of one list, and waits after a slow one", async () => {
    const store = createTestStore();
    store.setState({ selectedProject: { path: "/project" } });
    let running = 0;
    let mostRunning = 0;
    store.getState().reloadProjectSessions.mockImplementation(async () => {
      running += 1;
      mostRunning = Math.max(mostRunning, running);
      await new Promise((resolve) => setTimeout(resolve, 8000));
      running -= 1;
    });
    for (let i = 0; i < 60; i += 1) {
      change(store);
      await vi.advanceTimersByTimeAsync(500);
    }
    expect(mostRunning).toBe(1);
    // From 250ms, 13250ms and 26250ms: 8 s of reading, then 5 s of rest.
    expect(store.getState().reloadProjectSessions).toHaveBeenCalledTimes(3);
  });

  it("leaves the list alone while more rows are being loaded", async () => {
    const store = createTestStore();
    store.setState({
      selectedProject: { path: "/project" },
      isLoadingMoreSessions: true,
    });
    change(store);
    await vi.advanceTimersByTimeAsync(4000);
    expect(store.getState().reloadProjectSessions).not.toHaveBeenCalled();

    store.setState({ isLoadingMoreSessions: false });
    await vi.advanceTimersByTimeAsync(5000);
    expect(store.getState().reloadProjectSessions).toHaveBeenCalledTimes(1);
  });

  it("reloads the selected project's list for the open session, whatever key the event has", async () => {
    const store = createTestStore();
    store.setState({ selectedProject: { path: "copilot-cli:///repo" } });
    void store.getState().triggerSessionRefresh("copilot-cli://watch", path);
    await vi.advanceTimersByTimeAsync(250);
    expect(store.getState().reloadProjectSessions).toHaveBeenCalledTimes(1);
  });

  it("retries at the end when the reader scrolled up during the reload", async () => {
    const store = createTestStore();
    store.setState({ messages: [{}] });
    store.getState().selectSession.mockImplementationOnce(async () => {
      // `selectSession` leaves the response out: no `lastSessionLoad`.
      store.getState().setActiveSessionNearBottom(false);
    });
    change(store);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(store.getState().selectSession).toHaveBeenCalledTimes(1);

    store.getState().setActiveSessionNearBottom(true);
    await vi.advanceTimersByTimeAsync(5000);
    expect(store.getState().selectSession).toHaveBeenCalledTimes(2);
  });
});

describe("watcherSlice recent-edits invalidation", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-06-13T00:00:00Z"));
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("invalidates the Recent Edits cache for the project that changed", async () => {
    // `selectProject` reloads the session list and never touches analytics, so
    // this is the only place a file write can reach the cache. Without it the
    // panel serves pre-edit rows for as long as the project stays selected.
    const store = createTestStore();
    store.setState({ selectedProject: { path: "/project" } });

    await store.getState().triggerProjectRefresh("/project");

    expect(store.getState().invalidateRecentEdits).toHaveBeenCalledWith(
      "/project"
    );
  });

  it("invalidates even when the changed project is not the selected one", async () => {
    // The cache is keyed by the path it was fetched for, not by the current
    // selection, so an entry can outlive its project being deselected and be
    // served again on the way back.
    const store = createTestStore();
    store.setState({ selectedProject: { path: "/other" } });

    await store.getState().triggerProjectRefresh("/project");

    expect(store.getState().invalidateRecentEdits).toHaveBeenCalledWith(
      "/project"
    );
    expect(store.getState().selectProject).not.toHaveBeenCalled();
  });
});

describe("watcherSlice wildcard events", () => {
  // OpenCode stores sessions in SQLite, so the backend watcher cannot attribute
  // a write to one project/session and emits `opencode://*` instead. Strict
  // equality against the selection dropped every such event, leaving the WebUI
  // frozen until a manual refresh (#566).
  const opencodeSession: ClaudeSession = {
    ...selectedSession,
    file_path: "opencode://hash/session-id",
  };

  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-06-13T00:00:00Z"));
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("refreshes the selected OpenCode session and its project list", async () => {
    const store = createTestStore();
    store.setState({
      selectedSession: opencodeSession,
      selectedProject: { path: "opencode://hash" },
    });

    void store
      .getState()
      .triggerSessionRefresh("opencode://*", "opencode://*");

    await vi.advanceTimersByTimeAsync(2000);
    await flushMicrotasks();

    expect(store.getState().reloadProjectSessions).toHaveBeenCalledWith(
      { path: "opencode://hash" },
      { background: true }
    );
    expect(store.getState().selectSession).toHaveBeenCalledWith(
      opencodeSession,
      { reloadReason: "watcher" }
    );
    expect(Object.keys(store.getState().lastUpdateTime)).toEqual([
      "opencode://hash",
    ]);
  });

  // Copilot CLI keeps sub-agent runs in the session's own events.jsonl; the
  // open run is `<events.jsonl>#agent=<id>`, the event names the file.
  it("refreshes an open Copilot sub-agent when its events.jsonl changes", async () => {
    const events = "/home/me/.copilot/session-state/s1/events.jsonl";
    const run = { ...selectedSession, file_path: `${events}#agent=agent-7` };
    const store = createTestStore();
    store.setState({
      selectedSession: run,
      selectedProject: { path: "copilot-cli:///repo" },
    });

    void store.getState().triggerSessionRefresh("copilot-cli://watch", "/other/events.jsonl");
    await vi.advanceTimersByTimeAsync(2000);
    expect(store.getState().selectSession).not.toHaveBeenCalled();

    void store.getState().triggerSessionRefresh("copilot-cli://watch", events);
    await vi.advanceTimersByTimeAsync(2000);
    await flushMicrotasks();

    expect(store.getState().selectSession).toHaveBeenCalledWith(run, {
      reloadReason: "watcher",
    });
    expect(store.getState().reloadProjectSessions).toHaveBeenCalledWith(
      { path: "copilot-cli:///repo" },
      { background: true }
    );
  });

  it("ignores a wildcard from another provider", async () => {
    const store = createTestStore();
    store.setState({
      selectedSession: opencodeSession,
      selectedProject: { path: "opencode://hash" },
    });

    void store.getState().triggerSessionRefresh("codex://*", "codex://*");

    await vi.advanceTimersByTimeAsync(2000);
    await flushMicrotasks();

    expect(store.getState().selectSession).not.toHaveBeenCalled();
    expect(store.getState().reloadProjectSessions).not.toHaveBeenCalled();
  });
});

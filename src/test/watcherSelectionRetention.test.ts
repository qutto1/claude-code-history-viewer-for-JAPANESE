/**
 * #508. While a session is open, any write to its `.jsonl` dropped the app back
 * to the "select a session" empty state, so a session Claude Code was still
 * writing to could not be watched at all.
 *
 * The two slices are wired together here rather than mocked, because the bug
 * lives exactly in the seam: `watcherSlice` asks `projectSlice` to reload a
 * project, and `selectProject` is written for "the user picked a different
 * project" and clears the selection on the way. Mocking `selectProject`, as
 * `watcherSlice.test.ts` does, makes the bug invisible.
 */
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
import { create } from "zustand";
import { toast } from "sonner";
import { api } from "../services/api";
import { createWatcherSlice } from "../store/slices/watcherSlice";
import { createProjectSlice } from "../store/slices/projectSlice";
import type { FullAppStore } from "../store/slices/types";
import type { ClaudeProject, ClaudeSession } from "../types";

vi.mock("../services/api", () => ({ api: vi.fn() }));
vi.mock("sonner", () => ({
  toast: { error: vi.fn(), success: vi.fn(), warning: vi.fn() },
}));

const PROJECT: ClaudeProject = {
  name: "my-app",
  path: "/Users/alex/.claude/projects/-Users-alex-my-app",
  actual_path: "/Users/alex/my-app",
  session_count: 1,
  message_count: 2,
  last_modified: "2026-08-19T00:00:00.000Z",
};

const SESSION: ClaudeSession = {
  session_id: "s1",
  actual_session_id: "s1",
  file_path: "/Users/alex/.claude/projects/-Users-alex-my-app/s1.jsonl",
  project_name: "my-app",
  message_count: 2,
  first_message_time: "2026-08-19T00:00:00.000Z",
  last_message_time: "2026-08-19T00:00:01.000Z",
  last_modified: "2026-08-19T00:00:01.000Z",
  has_tool_use: false,
  has_errors: false,
};

const mockedApi = vi.mocked(api);

/**
 * Only the two slices under test, plus the handful of members they reach for on
 * the wider store. Building the whole app store would drag in every other
 * slice's initialisation for no benefit here.
 */
const createStore = () =>
  create<FullAppStore>()((set, get, store) => ({
    ...createProjectSlice(set, get, store),
    ...createWatcherSlice(set, get, store),
    // Reached by the refresh path; irrelevant to what is asserted, but they
    // have to be present or `scheduleSessionRefresh` throws on `messages`
    // before the session half of the refresh ever runs, which would leave the
    // 1500ms restore path untested while the assertions still passed.
    messages: [],
    parentSessionStack: [],
    activeSessionNearBottom: true,
    analytics: { currentView: "messages", recentEdits: null, recentEditsGeneration: 0 },
    selectSession: vi.fn().mockResolvedValue(undefined),
    invalidateRecentEdits: vi.fn(),
    clearSessionSearch: vi.fn(),
    clearTokenStats: vi.fn(),
    clearTargetMessage: vi.fn(),
    exitSessionSelectionMode: vi.fn(),
    setError: vi.fn(),
  }) as unknown as FullAppStore);

describe("#508 a file write must not clear the open session", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mockedApi.mockReset();
    // Every backend call the reload path makes returns the same one-session page.
    mockedApi.mockImplementation(async (command: string) => {
      if (command === "load_provider_sessions_page") {
        return { sessions: [SESSION], total: 1, nextOffset: 1, hasMore: false };
      }
      if (command === "load_session_messages_paginated") {
        return { messages: [], total: 0, nextOffset: 0, hasMore: false };
      }
      return null;
    });
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("keeps the session selected across a watcher-driven project reload", async () => {
    const store = createStore();
    store.setState({ selectedProject: PROJECT, selectedSession: SESSION });

    void store.getState().triggerSessionRefresh(PROJECT.path, SESSION.file_path);

    // The project reload fires at 250ms; the session refresh that would restore
    // the selection is on a 1500ms quiet period, so the gap between them is
    // where the empty state used to appear. Land inside it deliberately.
    await vi.advanceTimersByTimeAsync(400);

    expect(store.getState().selectedSession?.file_path).toBe(SESSION.file_path);
  });

  it("still has the session selected once everything settles", async () => {
    const store = createStore();
    store.setState({ selectedProject: PROJECT, selectedSession: SESSION });

    void store.getState().triggerSessionRefresh(PROJECT.path, SESSION.file_path);
    await vi.advanceTimersByTimeAsync(5000);

    expect(store.getState().selectedSession?.file_path).toBe(SESSION.file_path);
  });

  it("still clears the selection when the user picks a different project", async () => {
    // The nulling in `selectProject` is correct for its own case, and the fix
    // must not take it away: switching projects has to drop a session that
    // belongs to the project being left.
    const store = createStore();
    store.setState({ selectedProject: PROJECT, selectedSession: SESSION });

    await store.getState().selectProject({ ...PROJECT, path: "/other", name: "other" });

    expect(store.getState().selectedSession).toBeNull();
  });
});

/**
 * #508, second half. The watcher's project reload blanked the session list
 * before refetching it, so the sidebar emptied and refilled on every tick.
 * Measured against the running app: a single write took the list from 18 rows
 * to 1 and back within 29ms, and a session Claude Code is actively writing
 * produces a tick at least every 250ms.
 *
 * That is also what defeated the "don't refresh while the user has scrolled up"
 * deferral: the deferral guards the session refresh, but the project reload
 * fired regardless and churned the sidebar underneath the reader. Rather than
 * plumb the deferral through — which would hide genuinely new sessions from
 * someone mid-read — the reload is simply no longer disruptive.
 */
describe("#508 a watcher reload must not blank the session list", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mockedApi.mockReset();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  /** Holds the session page open so mid-flight state can be observed. */
  const deferredPage = () => {
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    mockedApi.mockImplementation(async (command: string) => {
      if (command === "load_provider_sessions_page") {
        await gate;
        return { sessions: [SESSION], total: 1, nextOffset: 1, hasMore: false };
      }
      return null;
    });
    return { release: () => release() };
  };

  it("keeps the rows on screen while the new page is in flight", async () => {
    const store = createStore();
    store.setState({
      selectedProject: PROJECT,
      selectedSession: SESSION,
      sessions: [SESSION],
    });

    const { release } = deferredPage();
    const pending = store.getState().reloadProjectSessions(PROJECT);

    // Mid-flight: this is the window the sidebar used to render empty in.
    expect(store.getState().sessions).toHaveLength(1);
    expect(store.getState().isLoadingSessions).toBe(false);

    release();
    await pending;
    expect(store.getState().sessions).toHaveLength(1);
  });

  it("still raises the spinner when there is genuinely nothing to show", async () => {
    // The flag means "the user has nothing to look at yet", so an empty list
    // must still get one. Suppressing it unconditionally would trade a flash
    // for a dead-looking sidebar on first load.
    const store = createStore();
    store.setState({ selectedProject: PROJECT, sessions: [] });

    const { release } = deferredPage();
    const pending = store.getState().reloadProjectSessions(PROJECT);

    expect(store.getState().isLoadingSessions).toBe(true);

    release();
    await pending;
    expect(store.getState().isLoadingSessions).toBe(false);
  });

  it("still clears the outgoing project's rows when switching projects", async () => {
    // The clear moved into `selectProject`; it must not have been lost. The
    // previous project's sessions must never render under the new project's
    // name.
    const store = createStore();
    store.setState({
      selectedProject: PROJECT,
      selectedSession: SESSION,
      sessions: [SESSION],
    });

    const { release } = deferredPage();
    const pending = store
      .getState()
      .selectProject({ ...PROJECT, path: "/other", name: "other" });

    expect(store.getState().sessions).toHaveLength(0);
    expect(store.getState().selectedSession).toBeNull();

    release();
    await pending;
  });
});

/**
 * A list extended with "load more" fell back to its first 250 rows on every
 * write, because the reload replaces it with page 1.
 */
describe("a watcher reload keeps the rows loaded with 'load more'", () => {
  const at = (second: number) => new Date(Date.UTC(2026, 7, 19, 0, 0, second)).toISOString();
  const row = (id: number, second: number): ClaudeSession => ({
    ...SESSION,
    session_id: `s${id}`,
    actual_session_id: `s${id}`,
    file_path: `${PROJECT.path}/s${id}.jsonl`,
    last_message_time: at(second),
  });
  /** What the backend lists, newest first; `s<n>` starts n-th from the end. */
  let disk: ClaudeSession[];
  const ids = (rows: ClaudeSession[]) => rows.map((session) => session.session_id);

  beforeEach(() => {
    vi.useFakeTimers();
    mockedApi.mockReset();
    disk = Array.from({ length: 900 }, (_, i) => row(900 - i, 900 - i));
    mockedApi.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
      if (command !== "load_provider_sessions_page") return null;
      const offset = args?.offset as number;
      const end = Math.min(offset + (args?.limit as number), disk.length);
      return {
        sessions: disk.slice(offset, end),
        total: disk.length,
        nextOffset: end,
        hasMore: end < disk.length,
      };
    });
  });
  afterEach(() => vi.useRealTimers());

  const extendedList = async () => {
    const store = createStore();
    await store.getState().selectProject(PROJECT);
    await store.getState().loadMoreSessions();
    await store.getState().loadMoreSessions();
    expect(store.getState().sessions).toHaveLength(750);
    return store;
  };
  const write = async (store: ReturnType<typeof createStore>) => {
    void store.getState().triggerSessionRefresh(PROJECT.path, disk[0]!.file_path);
    await vi.advanceTimersByTimeAsync(5000);
  };

  it("adds new and resumed sessions on top and loses no row", async () => {
    const store = await extendedList();
    const resumed = disk.find((session) => session.session_id === "s400")!;
    disk = [
      row(1001, 1001),
      { ...resumed, last_message_time: at(1000) },
      ...disk.filter((session) => session !== resumed),
    ];
    await write(store);

    expect(ids(store.getState().sessions)).toEqual(ids(disk.slice(0, 751)));
    expect(store.getState().hasMoreSessions).toBe(true);
    expect(store.getState().sessionsByProject[PROJECT.path]?.sessions).toHaveLength(751);

    await store.getState().loadMoreSessions();
    expect(ids(store.getState().sessions)).toEqual(ids(disk));
  });

  it("drops a session that is gone from the first page", async () => {
    const store = await extendedList();
    disk = disk.filter((session) => session.session_id !== "s890");
    await write(store);
    expect(ids(store.getState().sessions)).toEqual(ids(disk.slice(0, 749)));
    await store.getState().loadMoreSessions();
    expect(ids(store.getState().sessions)).toEqual(ids(disk));
  });

  it("drops a reported deletion below the first page and skips no row after it", async () => {
    const store = await extendedList();
    const gone = disk.find((session) => session.session_id === "s400")!;
    disk = disk.filter((session) => session !== gone);

    void store.getState().triggerSessionRefresh(PROJECT.path, gone.file_path, true);
    // At once: the row would open a file that is gone.
    expect(ids(store.getState().sessions)).not.toContain("s400");
    expect(ids(store.getState().sessionsByProject[PROJECT.path]!.sessions)).not.toContain("s400");
    expect(store.getState().sessionsTotal).toBe(899);

    await vi.advanceTimersByTimeAsync(5000);
    expect(ids(store.getState().sessions)).toEqual(ids(disk.slice(0, 749)));
    expect(store.getState().sessionsTotal).toBe(899);
    await store.getState().loadMoreSessions();
    expect(ids(store.getState().sessions)).toEqual(ids(disk));
  });

  it("keeps the open session on screen when its file is reported deleted", async () => {
    const store = await extendedList();
    const open = disk.find((session) => session.session_id === "s400")!;
    store.setState({ selectedSession: open });
    disk = disk.filter((session) => session !== open);
    void store.getState().triggerSessionRefresh(PROJECT.path, open.file_path, true);
    await vi.advanceTimersByTimeAsync(5000);
    expect(ids(store.getState().sessions)).not.toContain("s400");
    expect(store.getState().selectedSession).toBe(open);
  });

  it("drops a reported deletion from a project that is only expanded", async () => {
    const store = await extendedList();
    const other = { ...PROJECT, path: "/other" };
    await store.getState().ensureProjectSessionsLoaded(other);
    void store.getState().triggerSessionRefresh("codex://watch", disk[3]!.file_path, true);
    const entry = store.getState().sessionsByProject["/other"]!;
    expect(entry.sessions).toHaveLength(249);
    expect(entry).toMatchObject({ total: 899, offset: 249 });
  });

  /** Files without messages: the backend's offset counts them, its total does not. */
  describe("with files the list leaves out", () => {
    let hidden: Set<string>;
    beforeEach(() => {
      hidden = new Set(["s700", "s600"]);
      mockedApi.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
        if (command !== "load_provider_sessions_page") return null;
        const shown = (session: ClaudeSession) => !hidden.has(session.session_id);
        const sessions: ClaudeSession[] = [];
        let next = args?.offset as number;
        while (next < disk.length && sessions.length < (args?.limit as number)) {
          const session = disk[next++]!;
          if (shown(session)) sessions.push(session);
        }
        return {
          sessions,
          total: disk.filter(shown).length,
          nextOffset: next,
          hasMore: disk.slice(next).some(shown),
        };
      });
    });
    const expectEveryRowAfterLoadMore = async (store: ReturnType<typeof createStore>) => {
      await store.getState().loadMoreSessions();
      expect(new Set(ids(store.getState().sessions))).toEqual(
        new Set(ids(disk.filter((session) => !hidden.has(session.session_id))))
      );
    };

    it("skips no row after such a file gets its first message", async () => {
      const store = await extendedList();
      const started = disk.find((session) => session.session_id === "s700")!;
      hidden.delete("s700");
      disk = [
        { ...started, last_message_time: at(1000) },
        ...disk.filter((session) => session !== started),
      ];
      await write(store);
      await expectEveryRowAfterLoadMore(store);
    });

    it("skips no row after such a file is deleted", async () => {
      const store = await extendedList();
      disk = disk.filter((session) => session.session_id !== "s700");
      void store.getState().triggerSessionRefresh(PROJECT.path, `${PROJECT.path}/s700.jsonl`, true);
      await vi.advanceTimersByTimeAsync(5000);
      await expectEveryRowAfterLoadMore(store);
    });
  });

  it("still replaces the list for a filter change it overtakes", async () => {
    const store = await extendedList();
    disk = disk.filter((_, index) => index % 2 === 0);
    const filterReload = store.getState().reloadProjectSessions(PROJECT);
    await store.getState().reloadProjectSessions(PROJECT, { background: true });
    await filterReload;
    expect(ids(store.getState().sessions)).toEqual(ids(disk.slice(0, 250)));
  });

  it("reports a failed reload as a notification and keeps the list", async () => {
    const store = await extendedList();
    vi.mocked(toast.error).mockClear();
    mockedApi.mockRejectedValue(new Error("share is gone"));
    await write(store);
    expect(store.getState().error).toBeNull();
    expect(store.getState().sessions).toHaveLength(750);
    expect(toast.error).toHaveBeenCalledTimes(1);
  });
});

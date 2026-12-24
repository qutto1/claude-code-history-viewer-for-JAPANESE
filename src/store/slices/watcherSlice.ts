/**
 * Watcher Slice
 *
 * Manages file watcher state and triggers data refresh.
 */

import type { StateCreator } from "zustand";
import type { FullAppStore } from "./types";
import { notifyRefreshFailed } from "../../utils/refreshFailure";

// ============================================================================
// State Interface
// ============================================================================

export interface WatcherSliceState {
  watcherEnabled: boolean;
  lastUpdateTime: Record<string, number>; // projectPath -> timestamp
  activeSessionNearBottom: boolean;
}

export interface WatcherSliceActions {
  setWatcherEnabled: (enabled: boolean) => void;
  /** Drop the refreshes still waiting; a read already running finishes. */
  cancelPendingWatcherRefreshes: () => void;
  markProjectUpdated: (projectPath: string) => void;
  triggerProjectRefresh: (projectPath: string) => Promise<void>;
  /** `removed`: the change is that the session's file no longer exists. */
  triggerSessionRefresh: (
    projectPath: string,
    sessionPath: string,
    removed?: boolean
  ) => Promise<void>;
  setActiveSessionNearBottom: (nearBottom: boolean) => void;
}

export type WatcherSlice = WatcherSliceState & WatcherSliceActions;

// ============================================================================
// Initial State
// ============================================================================

const initialWatcherState: WatcherSliceState = {
  watcherEnabled: true,
  lastUpdateTime: {},
  activeSessionNearBottom: true,
};

const PROJECT_UPDATE_DEBOUNCE_MS = 250;
/** A session being written reports a change about twice a second, and each list
 *  reload reads the changed file again. Counted from the end of a reload: a
 *  large project's can take longer than this. */
const PROJECT_UPDATE_MIN_INTERVAL_MS = 5000;
const SESSION_REFRESH_QUIET_MS = 1500;
const SESSION_REFRESH_MIN_INTERVAL_MS = 5000;

/**
 * DB-backed providers (OpenCode's SQLite store) cannot attribute a write to a
 * single project/session at the filesystem level, so the watcher emits a
 * wildcard such as `opencode://*` meaning "refresh all OpenCode data"
 * (`src-tauri/src/commands/watcher.rs`). Strict-equality matching against the
 * selection discarded every one of those events (#566), so resolve a wildcard
 * to the current selection when it falls under the same prefix.
 */
const resolveWildcard = (
  pattern: string,
  selected: string | undefined
): string => {
  if (!pattern.endsWith("/*")) {
    return pattern;
  }
  const prefix = pattern.slice(0, -1);
  return selected && selected.startsWith(prefix) ? selected : pattern;
};

/**
 * An open Copilot sub-agent run is `<events.jsonl>#agent=<id>`
 * (`copilot_cli.rs`), a part of the session file the event names.
 */
const resolveChangedSession = (
  sessionPath: string,
  selected: string | undefined
): string =>
  selected?.startsWith(`${sessionPath}#agent=`)
    ? selected
    : resolveWildcard(sessionPath, selected);

// ============================================================================
// Slice Creator
// ============================================================================

export const createWatcherSlice: StateCreator<
  FullAppStore,
  [],
  [],
  WatcherSlice
> = (set, get) => {
  const projectUpdateTimers = new Map<string, ReturnType<typeof setTimeout>>();
  const sessionRefreshTimers = new Map<string, ReturnType<typeof setTimeout>>();
  const sessionRefreshInFlight = new Set<string>();
  const queuedSessionRefreshes = new Map<string, string>();
  const deferredSessionRefreshes = new Map<string, string>();
  const lastSessionRefreshAt = new Map<string, number>();
  const lastProjectUpdateAt = new Map<string, number>();
  const projectUpdatesInFlight = new Set<string>();
  /** Projects that changed while their list was being reloaded. */
  const queuedProjectUpdates = new Set<string>();
  /** Raised by a cancel, so that work it interrupted does not queue more. */
  let watchGeneration = 0;
  /** When the open session's last change was reported. */
  const lastSessionEventAt = new Map<string, number>();

  /**
   * Whether a load requested after the last reported change is on screen: the
   * refresh button, the periodic refresh or a filter change can read the file
   * while a watcher refresh waits, which then has nothing left to do.
   */
  const isChangeOnScreen = (sessionPath: string): boolean => {
    const load = get().lastSessionLoad;
    const eventAt = lastSessionEventAt.get(sessionPath);
    return (
      load?.sessionPath === sessionPath &&
      eventAt !== undefined &&
      load.startedAt > eventAt
    );
  };

  const cancelPendingWatcherRefreshes = () => {
    watchGeneration += 1;
    projectUpdateTimers.forEach((timer) => clearTimeout(timer));
    projectUpdateTimers.clear();
    queuedProjectUpdates.clear();
    sessionRefreshTimers.forEach((timer) => clearTimeout(timer));
    sessionRefreshTimers.clear();
    queuedSessionRefreshes.clear();
    deferredSessionRefreshes.clear();
  };

  /** Another load of this list is running that a reload would discard, or that
   *  reloads the list itself. */
  const isProjectListBusy = (projectPath: string): boolean => {
    const state = get();
    return (
      state.isRefreshingAllConversations ||
      (state.isLoadingMoreSessions &&
        state.selectedProject?.path === projectPath)
    );
  };

  const runProjectUpdate = async (projectPath: string) => {
    projectUpdatesInFlight.add(projectPath);
    try {
      // Reload the project's session list (not just a timestamp) so that a
      // newly-created session file — e.g. a Claude Code auto-continuation —
      // shows up, and superseded-chain-predecessor filtering on the backend
      // re-runs with the new file present. `triggerProjectRefresh` is a
      // no-op beyond marking the timestamp when `projectPath` isn't the
      // currently selected project, so this is safe to call unconditionally.
      await get().triggerProjectRefresh(projectPath);
    } finally {
      projectUpdatesInFlight.delete(projectPath);
      lastProjectUpdateAt.set(projectPath, Date.now());
      if (queuedProjectUpdates.delete(projectPath)) {
        scheduleProjectUpdated(projectPath);
      }
    }
  };

  const scheduleProjectUpdated = (projectPath: string) => {
    if (projectUpdateTimers.has(projectPath)) {
      return;
    }
    if (projectUpdatesInFlight.has(projectPath)) {
      queuedProjectUpdates.add(projectPath);
      return;
    }

    const elapsedSinceLastUpdate =
      Date.now() - (lastProjectUpdateAt.get(projectPath) ?? 0);
    const delay = Math.max(
      PROJECT_UPDATE_DEBOUNCE_MS,
      PROJECT_UPDATE_MIN_INTERVAL_MS - elapsedSinceLastUpdate
    );

    const timer = setTimeout(() => {
      projectUpdateTimers.delete(projectPath);
      if (isProjectListBusy(projectPath)) {
        lastProjectUpdateAt.set(projectPath, Date.now());
        scheduleProjectUpdated(projectPath);
        return;
      }
      void runProjectUpdate(projectPath);
    }, delay);

    projectUpdateTimers.set(projectPath, timer);
  };

  const clearSessionRefreshTimers = (sessionPath: string) => {
    const quietTimer = sessionRefreshTimers.get(sessionPath);
    if (quietTimer) {
      clearTimeout(quietTimer);
      sessionRefreshTimers.delete(sessionPath);
    }
  };

  /** Only while the session it was for is still open. */
  const reportRefreshError = (sessionPath: string, error: unknown) => {
    if (get().selectedSession?.file_path === sessionPath) {
      notifyRefreshFailed(error);
    }
  };

  const armQuietTimer = (sessionPath: string, delay: number) => {
    const quietTimer = setTimeout(() => {
      void flushSessionRefresh(sessionPath);
    }, delay);
    sessionRefreshTimers.set(sessionPath, quietTimer);
  };

  const flushSessionRefresh = async (sessionPath: string) => {
    clearSessionRefreshTimers(sessionPath);
    const queuedProjectPath = queuedSessionRefreshes.get(sessionPath);
    if (!queuedProjectPath) {
      return;
    }
    if (get().isRefreshingAllConversations) {
      // The full refresh reloads the open session too. Decide after it whether
      // anything is left to read.
      armQuietTimer(sessionPath, SESSION_REFRESH_QUIET_MS);
      return;
    }

    queuedSessionRefreshes.delete(sessionPath);
    if (isChangeOnScreen(sessionPath)) {
      return;
    }
    try {
      await runSessionRefresh(queuedProjectPath, sessionPath);
    } catch (error) {
      reportRefreshError(sessionPath, error);
    }
  };

  const scheduleSessionRefresh = (projectPath: string, sessionPath: string) => {
    scheduleProjectUpdated(projectPath);

    const selectedSession = get().selectedSession;
    if (!selectedSession || selectedSession.file_path !== sessionPath) {
      return Promise.resolve();
    }

    if (get().messages.length > 0 && !get().activeSessionNearBottom) {
      deferredSessionRefreshes.set(sessionPath, projectPath);
      clearSessionRefreshTimers(sessionPath);
      return Promise.resolve();
    }

    queuedSessionRefreshes.set(sessionPath, projectPath);
    if (sessionRefreshInFlight.has(sessionPath)) {
      return Promise.resolve();
    }

    const existingQuietTimer = sessionRefreshTimers.get(sessionPath);
    if (existingQuietTimer) {
      clearTimeout(existingQuietTimer);
    }

    const elapsedSinceLastRefresh =
      Date.now() - (lastSessionRefreshAt.get(sessionPath) ?? 0);
    const delay = Math.max(
      SESSION_REFRESH_QUIET_MS,
      SESSION_REFRESH_MIN_INTERVAL_MS - elapsedSinceLastRefresh
    );

    armQuietTimer(sessionPath, delay);

    return Promise.resolve();
  };

  const runSessionRefresh = async (
    projectPath: string,
    sessionPath: string
  ) => {
    if (sessionRefreshInFlight.has(sessionPath)) {
      queuedSessionRefreshes.set(sessionPath, projectPath);
      return;
    }

    const selectedSession = get().selectedSession;
    if (!selectedSession || selectedSession.file_path !== sessionPath) {
      return;
    }

    sessionRefreshInFlight.add(sessionPath);
    const generation = watchGeneration;

    try {
      await get().selectSession(selectedSession, { reloadReason: "watcher" });
    } catch (error) {
      reportRefreshError(sessionPath, error);
    } finally {
      lastSessionRefreshAt.set(sessionPath, Date.now());
      sessionRefreshInFlight.delete(sessionPath);

      const queuedProjectPath =
        queuedSessionRefreshes.get(sessionPath) ??
        // Scrolled up while the reload was in flight, so it was not applied
        // (`selectSession`): keep it for when the reader is back at the end.
        (generation === watchGeneration &&
        get().messages.length > 0 &&
        !get().activeSessionNearBottom &&
        !isChangeOnScreen(sessionPath)
          ? projectPath
          : undefined);
      queuedSessionRefreshes.delete(sessionPath);
      if (
        queuedProjectPath &&
        get().selectedSession?.file_path === sessionPath
      ) {
        void scheduleSessionRefresh(queuedProjectPath, sessionPath);
      }
    }
  };

  return {
    ...initialWatcherState,

    cancelPendingWatcherRefreshes,

    setWatcherEnabled: (enabled) => {
      if (!enabled) cancelPendingWatcherRefreshes();
      set({ watcherEnabled: enabled });
    },

    setActiveSessionNearBottom: (nearBottom) => {
      if (get().activeSessionNearBottom === nearBottom) {
        return;
      }

      set({ activeSessionNearBottom: nearBottom });

      const selectedSession = get().selectedSession;
      if (!selectedSession) {
        return;
      }

      const sessionPath = selectedSession.file_path;

      if (!nearBottom) {
        const queuedProjectPath = queuedSessionRefreshes.get(sessionPath);
        if (queuedProjectPath) {
          deferredSessionRefreshes.set(sessionPath, queuedProjectPath);
          queuedSessionRefreshes.delete(sessionPath);
        }
        clearSessionRefreshTimers(sessionPath);
        return;
      }

      const projectPath = deferredSessionRefreshes.get(sessionPath);
      if (!projectPath) {
        return;
      }

      deferredSessionRefreshes.delete(sessionPath);
      void scheduleSessionRefresh(projectPath, sessionPath);
    },

    markProjectUpdated: (projectPath) =>
      set((state) => ({
        lastUpdateTime: {
          ...state.lastUpdateTime,
          [projectPath]: Date.now(),
        },
      })),

    triggerProjectRefresh: async (projectPath) => {
      try {
        const { selectedProject, reloadProjectSessions } = get();

        // A session file changed, so any Recent Edits result cached for this
        // project describes the state before that write. The reload below
        // refreshes the session list but never touches analytics, so without
        // this the cache — which only started actually hitting once its key
        // was fixed — would serve pre-edit rows for as long as the project
        // stays selected, with the header refresh button the only way out.
        get().invalidateRecentEdits(projectPath);

        // Reload the selected project's sessions, keeping the open session
        // open. This used to call `selectProject`, which nulls
        // `selectedSession` because it is written for "the user picked a
        // different project" — so every write to an open session's JSONL
        // dropped the app to the empty state (#508).
        if (selectedProject && selectedProject.path === projectPath) {
          await reloadProjectSessions(selectedProject, { background: true });
        }
      } catch (error) {
        if (get().selectedProject?.path === projectPath) {
          notifyRefreshFailed(error);
        }
      } finally {
        // Always mark as updated regardless of success/failure
        get().markProjectUpdated(projectPath);
      }
    },

    triggerSessionRefresh: async (projectPath, sessionPath, removed) => {
      // Not left to the list reload: that one reads only the first page.
      if (removed) get().removeSessionFile(sessionPath);

      const { selectedProject, selectedSession } = get();
      const changedSession = resolveChangedSession(
        sessionPath,
        selectedSession?.file_path
      );
      const isOpenSession = changedSession === selectedSession?.file_path;
      if (isOpenSession) {
        lastSessionEventAt.set(changedSession, Date.now());
      }
      // The open session belongs to the selected project, whatever key the
      // event carries: Codex and Copilot CLI files do not tell their project.
      return scheduleSessionRefresh(
        selectedProject && isOpenSession
          ? selectedProject.path
          : resolveWildcard(projectPath, selectedProject?.path),
        changedSession
      );
    },
  };
};

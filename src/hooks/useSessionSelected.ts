import { useEffect, useRef } from "react";
import { useAppStore } from "@/store/useAppStore";
import type { ClaudeSession } from "@/types";

/**
 * Call `onSelected` when a session becomes selected, including selecting the
 * open one again.
 *
 * A reload of the session list replaces `selectedSession` with the same
 * session's newer row. With the file watcher running that happens on every
 * write, and it is not a selection, so it is ignored.
 */
export function useSessionSelected(
  selectedSession: ClaudeSession | null,
  onSelected: () => void
): void {
  const previousPath = useRef<string | null>(null);
  const callback = useRef(onSelected);
  useEffect(() => {
    callback.current = onSelected;
  });

  useEffect(() => {
    const path = selectedSession?.file_path ?? null;
    const wasOpen = path !== null && path === previousPath.current;
    previousPath.current = path;
    if (!selectedSession) return;
    if (wasOpen && useAppStore.getState().refreshedSessionRow === selectedSession) return;
    callback.current();
  }, [selectedSession]);
}

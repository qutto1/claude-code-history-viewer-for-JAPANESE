/**
 * With the file watcher running, a list reload replaces the open session's row
 * on every write; global statistics must not close because of it.
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderHook } from "@testing-library/react";
import type { ClaudeSession } from "@/types";
import { useAppStore } from "@/store/useAppStore";
import { useSessionSelected } from "./useSessionSelected";

const row = (path: string) => ({ file_path: path }) as unknown as ClaudeSession;
const pristine = useAppStore.getState();

function setup(initial: ClaudeSession | null) {
  const onSelected = vi.fn();
  const { rerender } = renderHook(
    ({ session }: { session: ClaudeSession | null }) => useSessionSelected(session, onSelected),
    { initialProps: { session: initial } }
  );
  return { onSelected, select: (session: ClaudeSession | null) => rerender({ session }) };
}

beforeEach(() => useAppStore.setState(pristine, true));

describe("useSessionSelected", () => {
  it("reports a new selection and selecting the open session again", () => {
    const { onSelected, select } = setup(null);
    expect(onSelected).not.toHaveBeenCalled();
    select(row("/a"));
    select(row("/a"));
    select(row("/b"));
    expect(onSelected).toHaveBeenCalledTimes(3);
  });

  it("ignores the open session's row being refreshed by a list reload", () => {
    const { onSelected, select } = setup(row("/a"));
    onSelected.mockClear();
    const refreshed = row("/a");
    useAppStore.setState({ refreshedSessionRow: refreshed });
    select(refreshed);
    expect(onSelected).not.toHaveBeenCalled();

    // Deselected and picked from the list again, it is a selection.
    select(null);
    select(refreshed);
    expect(onSelected).toHaveBeenCalledTimes(1);
  });
});

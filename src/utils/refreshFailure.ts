import { toast } from "sonner";
import i18n from "../i18n";

/**
 * Report a failed background refresh as a notification. Nobody asked for the
 * refresh and what is on screen is still valid, so it must never reach the
 * store's `error`, which replaces the whole app with the error screen. One id:
 * a file that keeps failing updates the same notification.
 */
export const notifyRefreshFailed = (error: unknown): void => {
  const detail = error instanceof Error ? error.message : String(error);
  toast.error(i18n.t("error.refreshFailed", { detail }), {
    id: "background-refresh-failed",
  });
};

/** The backend's wording for a session whose file no longer exists. */
const SESSION_FILE_MISSING = "Session file not found";

export const isSessionFileMissing = (error: unknown): boolean =>
  (error instanceof Error ? error.message : String(error)).startsWith(
    SESSION_FILE_MISSING
  );

/** Report that the session the user opened was deleted meanwhile. */
export const notifySessionFileMissing = (): void => {
  toast.error(i18n.t("error.sessionFileMissing"), { id: "session-file-missing" });
};

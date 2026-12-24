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

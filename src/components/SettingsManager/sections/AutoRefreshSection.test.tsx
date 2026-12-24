import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";

const platform = vi.hoisted(() => ({ tauri: true }));
vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: "en" } }),
}));
vi.mock("@/utils/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/utils/platform")>()),
  isTauri: () => platform.tauri,
}));

import { useAppStore } from "@/store/useAppStore";
import { DEFAULT_USER_METADATA } from "@/types";
import { AutoRefreshSection } from "./AutoRefreshSection";

const updateUserSettings = vi.fn(async () => {});
const renderSection = () => render(<AutoRefreshSection isExpanded onToggle={() => {}} />);
const liveSwitch = () => screen.queryByRole("switch", { name: "settings.autoRefresh.live" });

beforeEach(() => {
  platform.tauri = true;
  updateUserSettings.mockClear();
  useAppStore.setState({ userMetadata: DEFAULT_USER_METADATA, updateUserSettings });
});

describe("AutoRefreshSection live refresh (#820)", () => {
  it("is on when never set, and saves off", () => {
    renderSection();
    expect(liveSwitch()?.getAttribute("aria-checked")).toBe("true");
    fireEvent.click(liveSwitch()!);
    expect(updateUserSettings).toHaveBeenCalledWith({ liveRefresh: false });
  });

  it("shows off and saves on", () => {
    useAppStore.setState({
      userMetadata: { ...DEFAULT_USER_METADATA, settings: { liveRefresh: false } },
    });
    renderSection();
    expect(liveSwitch()?.getAttribute("aria-checked")).toBe("false");
    fireEvent.click(liveSwitch()!);
    expect(updateUserSettings).toHaveBeenCalledWith({ liveRefresh: true });
  });

  it("is not offered in the WebUI, whose server watches by itself", () => {
    platform.tauri = false;
    renderSection();
    expect(liveSwitch()).toBeNull();
    expect(screen.getByRole("switch", { name: "settings.autoRefresh.enable" })).toBeTruthy();
  });
});

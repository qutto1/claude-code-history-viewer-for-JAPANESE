import { beforeEach, describe, expect, it, vi } from "vitest";
import { create } from "zustand";
import { api } from "../services/api";
import { isTauri } from "../utils/platform";
import { createProjectSlice } from "../store/slices/projectSlice";
import type { FullAppStore } from "../store/slices/types";

const save = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("../services/api", () => ({ api: vi.fn() }));
vi.mock("../services/storage", () => ({
  storageAdapter: { load: async () => ({ set: async () => {}, save }) },
}));
vi.mock("../utils/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../utils/platform")>()),
  isTauri: vi.fn(() => true),
}));

const mockedApi = vi.mocked(api);
const createStore = () =>
  create<FullAppStore>()(
    (set, get, store) => createProjectSlice(set, get, store) as unknown as FullAppStore
  );

/** The desktop watcher reads the main Claude folder from the saved settings. */
describe("setClaudePath and the desktop watcher", () => {
  beforeEach(() => {
    save.mockClear();
    mockedApi.mockReset();
    vi.mocked(isTauri).mockReturnValue(true);
  });

  it("brings the watcher up to date once the folder is saved", async () => {
    mockedApi.mockImplementation(async () => {
      expect(save).toHaveBeenCalledTimes(1);
      return "watcher-started";
    });
    await createStore().getState().setClaudePath("D:\\work\\.claude");
    expect(mockedApi).toHaveBeenCalledWith("start_file_watcher");
  });

  it("raises no error when live refresh is off", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    mockedApi.mockRejectedValue("Live refresh is turned off");
    const store = createStore();
    await store.getState().setClaudePath("D:\\work\\.claude");
    await vi.waitFor(() => expect(warn).toHaveBeenCalled());
    expect(store.getState().error).toBeNull();
    warn.mockRestore();
  });

  it("leaves the server's watcher alone in the WebUI", async () => {
    vi.mocked(isTauri).mockReturnValue(false);
    await createStore().getState().setClaudePath("/work/.claude");
    expect(mockedApi).not.toHaveBeenCalled();
  });
});

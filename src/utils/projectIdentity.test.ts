import { describe, expect, it } from "vitest";
import type { ClaudeMessage, ClaudeProject } from "@/types";
import { collisionHints, projectForSearchResult, projectIdentityKey } from "./projectIdentity";

const project = (path: string, extra: Partial<ClaudeProject> = {}): ClaudeProject => ({
  name: "app",
  path,
  actual_path: path,
  session_count: 1,
  message_count: 1,
  last_modified: "",
  ...extra,
});
const result = (extra: Partial<ClaudeMessage>) =>
  ({ uuid: "u", sessionId: "s", timestamp: "", type: "user", ...extra }) as ClaudeMessage;

describe("projectForSearchResult", () => {
  const a = project("/store-a/app");
  const b = project("/store-b/app");
  const codex = project("/store-a/app", { provider: "codex" });

  it("resolves a result with a path to that exact project of its provider", () => {
    expect(projectForSearchResult(result({ projectName: "app", projectPath: b.path }), [a, b, codex])).toBe(b);
    expect(
      projectForSearchResult(result({ provider: "codex", projectName: "app", projectPath: codex.path }), [a, b, codex]),
    ).toBe(codex);
  });

  it("does not fall back to the name when the path is unknown", () => {
    expect(projectForSearchResult(result({ projectName: "app", projectPath: "/gone/app" }), [a])).toBeUndefined();
  });

  it("resolves a result without a path by name only when that is unambiguous", () => {
    expect(projectForSearchResult(result({ projectName: "app" }), [a, codex])).toBe(a);
    expect(projectForSearchResult(result({ projectName: "app" }), [a, b])).toBeUndefined();
    expect(projectForSearchResult(result({}), [a])).toBeUndefined();
  });
});

describe("projectIdentityKey", () => {
  it("keeps providers sharing a path apart and defaults to claude", () => {
    expect(projectIdentityKey({ path: "/p", provider: "codex" })).not.toBe(projectIdentityKey({ path: "/p" }));
    expect(projectIdentityKey({ path: "/p" })).toBe(projectIdentityKey({ path: "/p", provider: "claude" }));
  });
});

describe("collisionHints", () => {
  it("leaves rows with a unique label without a hint", () => {
    expect(
      collisionHints([
        { label: "web", hints: ["/work/web", "codex:///work/web"] },
        { label: "api", hints: ["/work/api", "codex:///work/api"] },
      ]),
    ).toEqual([undefined, undefined]);
  });

  it("tells colliding rows apart by the most readable level that differs", () => {
    expect(
      collisionHints([
        { label: "app", hints: ["/client-a/app", "/store/-client-a-app"] },
        { label: "web", hints: ["/work/web", "/store/-work-web"] },
        { label: "app", hints: ["/client-b/app", "/store/-client-b-app"] },
      ]),
    ).toEqual(["/client-a/app", undefined, "/client-b/app"]);
  });

  it("moves the whole colliding set to the next level when the readable one collides", () => {
    expect(
      collisionHints([
        { label: "app", hints: ["/work/app", "Claude Code · /work/app", "/store/-work-app"] },
        { label: "app", hints: ["/work/app", "Codex CLI · /work/app", "codex:///work/app"] },
      ]),
    ).toEqual(["Claude Code · /work/app", "Codex CLI · /work/app"]);
    expect(
      collisionHints([
        { label: "app", hints: ["/work/app", "Claude Code · /work/app", "/a/projects/-work-app"] },
        { label: "app", hints: ["/work/app", "Claude Code · /work/app", "/b/projects/-work-app"] },
      ]),
    ).toEqual(["/a/projects/-work-app", "/b/projects/-work-app"]);
  });

  it("gives no hint to a colliding row that knows nothing about its location", () => {
    expect(
      collisionHints([
        { label: "app", hints: [] },
        { label: "app", hints: ["/work/app"] },
      ]),
    ).toEqual([undefined, "/work/app"]);
  });
});

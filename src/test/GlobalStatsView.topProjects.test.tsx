import { render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { GlobalStatsView } from "../components/AnalyticsDashboard/views/GlobalStatsView";
import { TooltipProvider } from "../components/ui/tooltip";
import { useAppStore } from "../store/useAppStore";
import type { ClaudeProject, GlobalStatsSummary, ProjectRanking } from "../types";

vi.mock("react-i18next", async () => ({
  ...(await vi.importActual<typeof import("react-i18next")>("react-i18next")),
  useTranslation: () => ({
    t: (key: string, fallback?: unknown) => (typeof fallback === "string" ? fallback : key),
  }),
}));

const row = (name: string, provider: string, path: string): ProjectRanking => ({
  project_name: name,
  project_path: path,
  provider_id: provider,
  sessions: 1,
  messages: 2,
  tokens: 3,
});

const project = (provider: string, path: string, actualPath: string): ClaudeProject =>
  ({ name: "app", path, actual_path: actualPath, provider }) as ClaudeProject;

const renderRows = (top_projects: ProjectRanking[]) => {
  const summary: GlobalStatsSummary = {
    total_projects: top_projects.length,
    total_sessions: 0,
    total_messages: 0,
    total_tokens: 0,
    total_session_duration_minutes: 0,
    date_range: { days_span: 0 },
    token_distribution: { input: 0, output: 0, cache_creation: 0, cache_read: 0, reasoning: 0 },
    daily_stats: [],
    activity_heatmap: [],
    most_used_tools: [],
    most_used_skills: [],
    most_used_subagents: [],
    provider_distribution: [],
    model_distribution: [],
    top_projects,
  };
  return render(
    <TooltipProvider>
      <GlobalStatsView globalSummary={summary} globalConversationSummary={null} />
    </TooltipProvider>,
  );
};

describe("GlobalStatsView top projects", () => {
  const initialProjects = useAppStore.getState().projects;
  let consoleError: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    consoleError = vi.spyOn(console, "error").mockImplementation(() => {});
    useAppStore.setState({
      projects: [
        project("codex", "codex:///work/client-a/app", "/work/client-a/app"),
        // Same path under another provider must not lend its folder.
        project("claude", "codex:///work/client-b/app", "/wrong"),
      ],
    });
  });
  afterEach(() => {
    useAppStore.setState({ projects: initialProjects });
    consoleError.mockRestore();
  });

  it("shows the location of same-named projects only", () => {
    renderRows([
      row("app [codex]", "codex", "codex:///work/client-a/app"),
      row("app [codex]", "codex", "codex:///work/client-b/app"),
      row("web [codex]", "codex", "codex:///work/web"),
    ]);

    expect(screen.getAllByText("app [codex]")).toHaveLength(2);
    expect(screen.getByText("/work/client-a/app")).toBeInTheDocument();
    expect(screen.getByText("codex:///work/client-b/app")).toBeInTheDocument();
    expect(screen.queryByText("/wrong")).not.toBeInTheDocument();
    expect(screen.getByText("web [codex]")).toBeInTheDocument();
    expect(screen.queryByText("codex:///work/web")).not.toBeInTheDocument();
    expect(consoleError.mock.calls.flat().join(" ")).not.toContain("same key");
  });

  it("shows no location for a summary without paths", () => {
    renderRows([{ project_name: "app", sessions: 1, messages: 2, tokens: 3 }]);
    expect(screen.getByText("app")).toBeInTheDocument();
  });
});

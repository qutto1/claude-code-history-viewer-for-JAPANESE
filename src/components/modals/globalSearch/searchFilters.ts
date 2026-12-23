import type { ClaudeProject, ProviderId } from "@/types";
import { getPathLeaf } from "@/utils/pathUtils";
import { buildDateRange, type DateFilterSelection, type DateRangeError } from "./dateRangeFilter";

export type MessageTypeFilter = "all" | "user" | "assistant";

/** What identifies the project a search is narrowed to. */
export type SelectedSearchProject = Pick<ClaudeProject, "provider" | "path">;

/**
 * Providers whose search results carry the same opaque path as the project
 * list. The others report a folder name at most.
 */
const PROJECT_PATH_PROVIDERS: readonly ProviderId[] = ["claude", "codex", "copilot"];

export interface SearchFilterState {
    /** Null searches every project. */
    selectedProject: SelectedSearchProject | null;
    messageTypeFilter: MessageTypeFilter;
    dateFilter: DateFilterSelection;
}

export interface SearchFilters {
    /** Folder names. */
    projects?: string[];
    /** Exact project paths, as the project list has them. */
    projectPaths?: string[];
    messageType?: "user" | "assistant";
    dateRange?: [string, string];
}

export interface BuildSearchFiltersResult {
    filters: SearchFilters;
    /** Set when the filter state cannot be searched (do not call the backend). */
    error?: DateRangeError;
}

/** Translate the modal's filter state into the backend `filters` payload. */
export const buildSearchFilters = (state: SearchFilterState, now: Date): BuildSearchFiltersResult => {
    const filters: SearchFilters = {};
    if (state.selectedProject != null) {
        const { path, provider = "claude" } = state.selectedProject;
        if (PROJECT_PATH_PROVIDERS.includes(provider)) filters.projectPaths = [path];
        else filters.projects = [getPathLeaf(path) || path];
    }
    if (state.messageTypeFilter !== "all") {
        filters.messageType = state.messageTypeFilter;
    }
    const { range, error } = buildDateRange(state.dateFilter, now);
    if (error != null) return { filters, error };
    if (range != null) filters.dateRange = range;
    return { filters };
};

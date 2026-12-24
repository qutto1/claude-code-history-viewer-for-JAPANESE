use crate::commands::session::{
    ensure_search_active, search_messages_with_cancel, SearchCancelToken, SEARCH_CANCELLED,
};
use crate::models::{ClaudeMessage, ClaudeProject, ClaudeSession, MessagePage};
use crate::providers;
use crate::utils::{parse_rfc3339_utc, search_result_priority};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

/// Parameter for passing custom Claude paths from frontend
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomClaudePathParam {
    pub path: String,
    pub label: Option<String>,
}

// Only these providers have WSL-specific loaders that accept UNC-backed paths.
// Other providers remain native-only even when WSL search is enabled.
const WSL_SEARCHABLE_PROVIDER_IDS: &[&str] = &["claude", "copilot"];

fn is_wsl_search_provider(provider: &str) -> bool {
    WSL_SEARCHABLE_PROVIDER_IDS.contains(&provider)
}

/// Keep native provider selection separate from WSL provider routing.
///
/// The optional request list is used by newer clients to make the source split
/// explicit. Older clients can omit it; in that case we derive the safe WSL
/// subset from the native provider selection. In both cases, the backend
/// validates the provider capability and active-provider membership.
fn select_wsl_search_providers(
    native_providers: &[String],
    requested_wsl_providers: Option<&[String]>,
) -> Vec<String> {
    let requested = requested_wsl_providers.unwrap_or(native_providers);

    requested
        .iter()
        .filter(|provider| native_providers.iter().any(|native| native == *provider))
        .filter(|provider| is_wsl_search_provider(provider.as_str()))
        .cloned()
        .collect()
}

fn compare_global_search_results(
    a: &ClaudeMessage,
    b: &ClaudeMessage,
    query_lower: &str,
) -> Ordering {
    search_result_priority(a, query_lower)
        .cmp(&search_result_priority(b, query_lower))
        .then_with(|| {
            match (
                parse_rfc3339_utc(&a.timestamp),
                parse_rfc3339_utc(&b.timestamp),
            ) {
                (Some(a_ts), Some(b_ts)) => b_ts.cmp(&a_ts),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => b.timestamp.cmp(&a.timestamp),
            }
        })
}

/// Detect all available providers
#[tauri::command]
pub async fn detect_providers() -> Result<Vec<providers::ProviderInfo>, String> {
    Ok(providers::detect_providers())
}

/// Scan projects from all (or selected) providers
#[tauri::command]
pub async fn scan_all_projects(
    claude_path: Option<String>,
    active_providers: Option<Vec<String>>,
    custom_claude_paths: Option<Vec<CustomClaudePathParam>>,
    wsl_enabled: Option<bool>,
    wsl_excluded_distros: Option<Vec<String>>,
) -> Result<Vec<ClaudeProject>, String> {
    let providers_to_scan = active_providers.unwrap_or_else(|| {
        vec![
            "claude".to_string(),
            "codex".to_string(),
            "continue".to_string(),
            "pearai".to_string(),
            "copilot".to_string(),
            "gemini".to_string(),
            "goose".to_string(),
            "grok".to_string(),
            "kilo".to_string(),
            "kimi".to_string(),
            "forgecode".to_string(),
            "opencode".to_string(),
            "openinterpreter".to_string(),
            "pi".to_string(),
            "ompi".to_string(),
            "qwen".to_string(),
            "cline".to_string(),
            "crush".to_string(),
            "cursor".to_string(),
            "cursor-agent".to_string(),
            "aider".to_string(),
            "amazonq".to_string(),
            "antigravity".to_string(),
            "codebuddy".to_string(),
            "kiro".to_string(),
            "llm".to_string(),
            "zed".to_string(),
            "openhands".to_string(),
            "trae".to_string(),
            "vibe".to_string(),
            "zcode".to_string(),
        ]
    });

    let mut all_projects = Vec::new();

    // Claude (default path)
    if providers_to_scan.iter().any(|p| p == "claude") {
        let claude_base = claude_path.or_else(providers::claude::get_base_path);
        if let Some(base) = claude_base {
            match crate::commands::project::scan_projects(base).await {
                Ok(mut projects) => {
                    for p in &mut projects {
                        if p.provider.is_none() {
                            p.provider = Some("claude".to_string());
                        }
                    }
                    all_projects.extend(projects);
                }
                Err(e) => {
                    log::warn!("Claude scan failed: {e}");
                }
            }
        }

        // Claude (custom paths)
        if let Some(ref custom_paths) = custom_claude_paths {
            for custom in custom_paths {
                let custom_base = std::path::PathBuf::from(&custom.path);
                if let Err(e) = crate::utils::validate_custom_claude_path(&custom_base) {
                    log::warn!("Skipping invalid custom Claude path: {e}");
                    continue;
                }
                match crate::commands::project::scan_projects(custom.path.clone()).await {
                    Ok(mut projects) => {
                        for p in &mut projects {
                            if p.provider.is_none() {
                                p.provider = Some("claude".to_string());
                            }
                            p.custom_directory_label.clone_from(&custom.label);
                        }
                        all_projects.extend(projects);
                    }
                    Err(e) => {
                        log::warn!("Custom Claude path scan failed ({}): {e}", custom.path);
                    }
                }
            }
        }
    }

    // Synchronous, self-contained provider scanners — all share the signature
    // `fn() -> Result<Vec<ClaudeProject>, String>` and read independent data
    // sources. They previously ran sequentially, which made startup scale with
    // the (now ~25) provider count: several open SQLite databases with a 5s
    // busy_timeout, so a single locked DB (its tool running concurrently) stalled
    // the whole scan, and multiple locked DBs stacked into tens of seconds (#434).
    // Running them concurrently on the blocking pool turns that worst case from a
    // sum into a single overlapped wait. The `("name", fn)` label here is the
    // provider id matched against `providers_to_scan`, not the display name.
    type SyncScanner = fn() -> Result<Vec<ClaudeProject>, String>;
    let sync_scanners: &[(&str, SyncScanner)] = &[
        ("codex", providers::codex::scan_projects),
        ("continue", providers::continue_dev::scan_projects),
        ("pearai", providers::pearai::scan_projects),
        ("gemini", providers::gemini::scan_projects),
        ("goose", providers::goose::scan_projects),
        ("grok", providers::grok::scan_projects),
        ("kilo", providers::kilo::scan_projects),
        ("kimi", providers::kimi::scan_projects),
        ("forgecode", providers::forgecode::scan_projects),
        ("opencode", providers::opencode::scan_projects),
        ("openinterpreter", providers::openinterpreter::scan_projects),
        ("pi", providers::pi::scan_projects),
        ("ompi", providers::ompi::scan_projects),
        ("qwen", providers::qwen::scan_projects),
        ("zed", providers::zed::scan_projects),
        ("openhands", providers::openhands::scan_projects),
        ("trae", providers::trae::scan_projects),
        ("vibe", providers::vibe::scan_projects),
        ("cline", providers::cline::scan_projects),
        ("cursor", providers::cursor::scan_projects),
        ("crush", providers::crush::scan_projects),
        ("cursor-agent", providers::cursor_agent::scan_projects),
        ("aider", providers::aider::scan_projects),
        ("amazonq", providers::amazon_q::scan_projects),
        ("antigravity", providers::antigravity::scan_projects),
        ("codebuddy", providers::codebuddy::scan_projects),
        ("kiro", providers::kiro::scan_projects),
        ("llm", providers::llm::scan_projects),
        ("copilot", providers::copilot::scan_projects),
        ("zcode", providers::zcode::scan_projects),
    ];

    // Spawn every enabled scanner up front so they run concurrently on the
    // blocking pool; awaiting the handles afterwards collects them in spawn
    // order without serializing the work.
    let scan_handles: Vec<_> = sync_scanners
        .iter()
        .filter(|(name, _)| providers_to_scan.iter().any(|p| p == name))
        .map(|(name, scan)| {
            let name = *name;
            let scan = *scan;
            tauri::async_runtime::spawn_blocking(move || (name, scan()))
        })
        .collect();

    for handle in scan_handles {
        match handle.await {
            Ok((_, Ok(projects))) => all_projects.extend(projects),
            Ok((name, Err(e))) => log::warn!("{name} scan failed: {e}"),
            Err(join_err) => log::warn!("Provider scan task failed to join: {join_err}"),
        }
    }

    // WSL scanning
    if wsl_enabled.unwrap_or(false)
        && providers_to_scan
            .iter()
            .any(|p| matches!(p.as_str(), "claude" | "copilot"))
    {
        let excluded = wsl_excluded_distros.unwrap_or_default();

        for (distro, home_path) in resolve_active_wsl_distros(&excluded) {
            let wsl_label = format!("WSL: {}", distro.name);

            if providers_to_scan.iter().any(|p| p == "claude") {
                let claude_linux_path = home_path.join(".claude");
                if let Some(unc_path) =
                    crate::wsl::resolve_wsl_provider_path(&distro.name, &claude_linux_path)
                {
                    let unc_str = unc_path.to_string_lossy().to_string();
                    match crate::commands::project::scan_projects(unc_str).await {
                        Ok(mut projects) => {
                            for p in &mut projects {
                                if p.provider.is_none() {
                                    p.provider = Some("claude".to_string());
                                }
                                p.custom_directory_label = Some(wsl_label.clone());
                            }
                            all_projects.extend(projects);
                        }
                        Err(e) => {
                            log::warn!("WSL: Claude scan failed for '{}': {e}", distro.name);
                        }
                    }
                }
            }

            if providers_to_scan.iter().any(|p| p == "copilot") {
                // Copilot CLI/Desktop base
                let copilot_linux_path = home_path.join(".copilot");
                let copilot_base =
                    crate::wsl::resolve_wsl_provider_path(&distro.name, &copilot_linux_path)
                        .map(|p| p.to_string_lossy().to_string());

                // Iterate VS Code user-data dirs (Stable + Insiders).
                let vscode_bases: Vec<(std::path::PathBuf, &'static str)> =
                    wsl_vscode_user_data_paths(&home_path)
                        .into_iter()
                        .filter_map(|(linux_path, editor_label)| {
                            crate::wsl::resolve_wsl_provider_path(&distro.name, &linux_path)
                                .map(|unc| (unc, editor_label))
                        })
                        .collect();

                // Single Copilot scan covering Copilot CLI/Desktop on this
                // distro plus the canonical Stable VS Code user-data root when
                // available. If only Insiders/VSCodium exists, preserve that
                // source label instead of showing it as plain Stable.
                let canonical_index = select_wsl_vscode_base_index(&vscode_bases);
                let canonical_vscode = canonical_index.map(|idx| vscode_bases[idx].0.clone());
                let canonical_label = canonical_index
                    .map(|idx| {
                        let editor_label = vscode_bases[idx].1;
                        if editor_label == "VS Code Server" {
                            wsl_label.clone()
                        } else {
                            format!("{wsl_label} ({editor_label})")
                        }
                    })
                    .unwrap_or_else(|| wsl_label.clone());
                if copilot_base.is_some() || canonical_vscode.is_some() {
                    match providers::copilot::scan_projects_from_paths(
                        copilot_base.as_deref(),
                        canonical_vscode.as_deref(),
                        Some(&canonical_label),
                    ) {
                        Ok(projects) => all_projects.extend(projects),
                        Err(e) => {
                            log::warn!("WSL: Copilot scan failed for '{}': {e}", distro.name);
                        }
                    }
                }

                // Additional VS Code-family roots (we want each shown — the
                // aggregator scans one base at a time, so call it again).
                for (idx, (unc_path, editor_label)) in vscode_bases.into_iter().enumerate() {
                    if Some(idx) == canonical_index {
                        continue;
                    }
                    let label = format!("{wsl_label} ({editor_label})");
                    match providers::copilot::scan_projects_from_paths(
                        None,
                        Some(unc_path.as_path()),
                        Some(&label),
                    ) {
                        Ok(projects) => all_projects.extend(projects),
                        Err(e) => {
                            log::warn!(
                                "WSL: Copilot ({editor_label}) scan failed for '{}': {e}",
                                distro.name
                            );
                        }
                    }
                }
            }
        }
    }

    // Hide empty containers that have no session files regardless of provider.
    all_projects.retain(|project| project.session_count > 0);

    all_projects.sort_by(|a, b| {
        match (
            parse_rfc3339_utc(&a.last_modified),
            parse_rfc3339_utc(&b.last_modified),
        ) {
            (Some(a_ts), Some(b_ts)) => b_ts.cmp(&a_ts),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => b.last_modified.cmp(&a.last_modified),
        }
    });
    Ok(all_projects)
}

/// Load sessions for a specific provider's project
#[tauri::command]
pub async fn load_provider_sessions(
    provider: String,
    project_path: String,
    exclude_sidechain: Option<bool>,
) -> Result<Vec<ClaudeSession>, String> {
    let exclude = exclude_sidechain.unwrap_or(false);

    match provider.as_str() {
        "claude" => {
            let mut sessions =
                crate::commands::session::load_project_sessions(project_path, Some(exclude))
                    .await?;
            for s in &mut sessions {
                if s.provider.is_none() {
                    s.provider = Some("claude".to_string());
                }
            }
            Ok(sessions)
        }
        "codex" => providers::codex::load_sessions(&project_path, exclude),
        "continue" => providers::continue_dev::load_sessions(&project_path, exclude),
        "pearai" => providers::pearai::load_sessions(&project_path, exclude),
        "copilot" => providers::copilot::load_sessions(&project_path, exclude),
        "zcode" => providers::zcode::load_sessions(&project_path, exclude),
        "gemini" => providers::gemini::load_sessions(&project_path, exclude),
        "goose" => providers::goose::load_sessions(&project_path, exclude),
        "grok" => providers::grok::load_sessions(&project_path, exclude),
        "kilo" => providers::kilo::load_sessions(&project_path, exclude),
        "kimi" => providers::kimi::load_sessions(&project_path, exclude),
        "forgecode" => providers::forgecode::load_sessions(&project_path, exclude),
        "opencode" => providers::opencode::load_sessions(&project_path, exclude),
        "openinterpreter" => providers::openinterpreter::load_sessions(&project_path, exclude),
        "pi" => providers::pi::load_sessions(&project_path, exclude),
        "ompi" => providers::ompi::load_sessions(&project_path, exclude),
        "qwen" => providers::qwen::load_sessions(&project_path, exclude),
        "cline" => providers::cline::load_sessions(&project_path, exclude),
        "crush" => providers::crush::load_sessions(&project_path, exclude),
        "cursor" => providers::cursor::load_sessions(&project_path, exclude),
        "cursor-agent" => providers::cursor_agent::load_sessions(&project_path, exclude),
        "aider" => providers::aider::load_sessions(&project_path, exclude),
        "amazonq" => providers::amazon_q::load_sessions(&project_path, exclude),
        "antigravity" => providers::antigravity::load_sessions(&project_path, exclude),
        "codebuddy" => providers::codebuddy::load_sessions(&project_path, exclude),
        "kiro" => providers::kiro::load_sessions(&project_path, exclude),
        "llm" => providers::llm::load_sessions(&project_path, exclude),
        "zed" => providers::zed::load_sessions(&project_path, exclude),
        "openhands" => providers::openhands::load_sessions(&project_path, exclude),
        "trae" => providers::trae::load_sessions(&project_path, exclude),
        "vibe" => providers::vibe::load_sessions(&project_path, exclude),
        _ => Err(format!("Unknown provider: {provider}")),
    }
}

fn sort_sessions_by_recency(sessions: &mut [ClaudeSession]) {
    sessions.sort_by(|a, b| {
        match (
            parse_rfc3339_utc(&a.last_message_time),
            parse_rfc3339_utc(&b.last_message_time),
        ) {
            (Some(a_ts), Some(b_ts)) => b_ts.cmp(&a_ts),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => b.last_modified.cmp(&a.last_modified),
        }
    });
}

/// Load a page of sessions for a provider's project.
///
/// Claude uses a cache-aware fast path that avoids parsing every JSONL file.
/// Other providers keep their existing loaders and only paginate the result for
/// now, preserving behavior while giving the frontend one API shape.
#[tauri::command]
pub async fn load_provider_sessions_page(
    provider: String,
    project_path: String,
    exclude_sidechain: Option<bool>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<crate::commands::session::SessionPage, String> {
    let offset = offset.unwrap_or(0);
    let limit = limit.unwrap_or(250).clamp(1, 500);

    if provider == "claude" {
        let mut page = crate::commands::session::load_project_sessions_page(
            project_path,
            exclude_sidechain,
            Some(offset),
            Some(limit),
        )
        .await?;
        for session in &mut page.sessions {
            if session.provider.is_none() {
                session.provider = Some("claude".to_string());
            }
        }
        return Ok(page);
    }

    let mut sessions =
        load_provider_sessions(provider.clone(), project_path, exclude_sidechain).await?;
    for session in &mut sessions {
        if session.provider.is_none() {
            session.provider = Some(provider.clone());
        }
    }
    sort_sessions_by_recency(&mut sessions);

    let total = sessions.len();
    let page_sessions: Vec<ClaudeSession> = sessions.into_iter().skip(offset).take(limit).collect();
    let next_offset = offset.saturating_add(page_sessions.len());

    Ok(crate::commands::session::SessionPage {
        sessions: page_sessions,
        total,
        offset,
        limit,
        next_offset,
        has_more: next_offset < total,
    })
}

/// Look up the selected session by file path, for a list that only reloaded
/// its first page.
///
/// `Ok(None)` means the session is gone. Only Claude has a single-file path
/// (and a metadata cache); other providers return an error, which the frontend
/// treats as "unknown" and falls back to its previous behavior.
#[tauri::command]
pub async fn load_provider_session_by_path(
    provider: String,
    project_path: String,
    file_path: String,
    exclude_sidechain: Option<bool>,
) -> Result<Option<ClaudeSession>, String> {
    if provider != "claude" {
        return Err(format!(
            "Single-session lookup is not supported for provider: {provider}"
        ));
    }
    let session = tauri::async_runtime::spawn_blocking(move || {
        crate::commands::session::find_project_session_by_path(
            &project_path,
            &file_path,
            exclude_sidechain,
        )
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))??;
    Ok(session.map(|mut session| {
        if session.provider.is_none() {
            session.provider = Some("claude".to_string());
        }
        session
    }))
}

/// Default / maximum page size for `load_provider_messages_paginated`.
const DEFAULT_MESSAGE_PAGE_SIZE: usize = 200;
const MAX_MESSAGE_PAGE_LIMIT: usize = 500;

/// Load raw (pre-merge) messages for a non-Claude provider.
/// Single source of truth for the provider dispatch — used by both the full
/// and the paginated entry points so they cannot drift.
fn load_non_claude_messages(
    provider: &str,
    session_path: &str,
) -> Result<Vec<ClaudeMessage>, String> {
    match provider {
        "codex" => providers::codex::load_messages(session_path),
        "continue" => providers::continue_dev::load_messages(session_path),
        "pearai" => providers::pearai::load_messages(session_path),
        "copilot" => providers::copilot::load_messages(session_path),
        "zcode" => providers::zcode::load_messages(session_path),
        "gemini" => providers::gemini::load_messages(session_path),
        "goose" => providers::goose::load_messages(session_path),
        "grok" => providers::grok::load_messages(session_path),
        "kilo" => providers::kilo::load_messages(session_path),
        "kimi" => providers::kimi::load_messages(session_path),
        "forgecode" => providers::forgecode::load_messages(session_path),
        "opencode" => providers::opencode::load_messages(session_path),
        "openinterpreter" => providers::openinterpreter::load_messages(session_path),
        "pi" => providers::pi::load_messages(session_path),
        "ompi" => providers::ompi::load_messages(session_path),
        "qwen" => providers::qwen::load_messages(session_path),
        "cline" => providers::cline::load_messages(session_path),
        "crush" => providers::crush::load_messages(session_path),
        "cursor" => providers::cursor::load_messages(session_path),
        "cursor-agent" => providers::cursor_agent::load_messages(session_path),
        "aider" => providers::aider::load_messages(session_path),
        "amazonq" => providers::amazon_q::load_messages(session_path),
        "antigravity" => providers::antigravity::load_messages(session_path),
        "codebuddy" => providers::codebuddy::load_messages(session_path),
        "kiro" => providers::kiro::load_messages(session_path),
        "llm" => providers::llm::load_messages(session_path),
        "zed" => providers::zed::load_messages(session_path),
        "openhands" => providers::openhands::load_messages(session_path),
        "trae" => providers::trae::load_messages(session_path),
        "vibe" => providers::vibe::load_messages(session_path),
        _ => Err(format!("Unknown provider: {provider}")),
    }
}

/// Load messages from a specific provider's session
#[tauri::command]
pub async fn load_provider_messages(
    provider: String,
    session_path: String,
) -> Result<Vec<ClaudeMessage>, String> {
    let messages = if provider == "claude" {
        let mut messages = crate::commands::session::load_session_messages(session_path).await?;
        for m in &mut messages {
            if m.provider.is_none() {
                m.provider = Some("claude".to_string());
            }
        }
        messages
    } else {
        load_non_claude_messages(&provider, &session_path)?
    };

    Ok(merge_tool_execution_messages(messages))
}

/// Chat-style slice over an already-materialized, chronologically ordered
/// message list: `offset` counts messages already loaded from the NEWEST end,
/// so offset 0 returns the newest `limit` messages and increasing offsets walk
/// toward the beginning of the session.
fn paginate_messages_chat_style(
    mut messages: Vec<ClaudeMessage>,
    offset: usize,
    limit: usize,
) -> MessagePage {
    let total_count = messages.len();
    let remaining = total_count.saturating_sub(offset);
    let to_load = limit.min(remaining);
    let start = remaining - to_load;
    let page: Vec<ClaudeMessage> = messages.drain(start..remaining).collect();

    MessagePage {
        messages: page,
        total_count,
        has_more: start > 0,
        next_offset: offset + to_load,
    }
}

/// Paginated variant of `load_provider_messages` (chat-style: offset 0 = newest).
///
/// - `claude` uses the mmap fast path (`load_session_messages_paginated`):
///   offsets are in PRE-merge index space (stable across pages, consistent with
///   `get_session_message_count`), and tool-result merging is applied WITHIN
///   the returned window. A `tool_result` whose matching `tool_use` lives in an
///   older, unloaded page stays unmerged and renders via the standalone
///   `tool_result` renderers — a boundary-only artifact.
/// - Other providers materialize the full session server-side (as they always
///   have), merge, then slice — bounding the IPC payload and frontend memory.
///
/// A session whose file is gone fails with "Session file not found: …" for
/// every provider; the viewer then drops its row (`refreshFailure.ts`).
#[tauri::command]
pub async fn load_provider_messages_paginated(
    provider: String,
    session_path: String,
    offset: Option<usize>,
    limit: Option<usize>,
    exclude_sidechain: Option<bool>,
) -> Result<MessagePage, String> {
    load_message_page(
        provider,
        session_path.clone(),
        offset,
        limit,
        exclude_sidechain,
    )
    .await
    .map_err(|error| {
        if is_session_file_gone(&session_path) {
            format!("Session file not found: {session_path}")
        } else {
            error
        }
    })
}

/// Whether `session_path` is a file path that names nothing. A provider id
/// (`scheme://…`) is not one, and a `#…` suffix names a part of the file.
fn is_session_file_gone(session_path: &str) -> bool {
    let is_gone = |path: &str| {
        std::fs::symlink_metadata(path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    };
    std::path::Path::new(session_path).is_absolute()
        && is_gone(session_path)
        && session_path
            .rsplit_once('#')
            .map_or(true, |(file, _)| is_gone(file))
}

async fn load_message_page(
    provider: String,
    session_path: String,
    offset: Option<usize>,
    limit: Option<usize>,
    exclude_sidechain: Option<bool>,
) -> Result<MessagePage, String> {
    let offset = offset.unwrap_or(0);
    let limit = limit
        .unwrap_or(DEFAULT_MESSAGE_PAGE_SIZE)
        .clamp(1, MAX_MESSAGE_PAGE_LIMIT);

    if provider == "claude" {
        let mut page = crate::commands::session::load_session_messages_paginated(
            session_path,
            offset,
            limit,
            exclude_sidechain,
        )
        .await?;
        for m in &mut page.messages {
            if m.provider.is_none() {
                m.provider = Some("claude".to_string());
            }
        }
        page.messages = merge_tool_execution_messages(page.messages);
        return Ok(page);
    }

    let messages = load_non_claude_messages(&provider, &session_path)?;
    let mut merged = merge_tool_execution_messages(messages);
    if exclude_sidechain.unwrap_or(false) {
        merged.retain(|m| !m.is_sidechain.unwrap_or(false));
    }
    Ok(paginate_messages_chat_style(merged, offset, limit))
}

/// Find how far from the NEWEST visible message a uuid sits (0 = newest).
/// Returns `None` when the uuid is not present. Loading a chat-style window
/// with `offset = 0, limit = result + 1` guarantees the message is included —
/// this powers deep links (global search jumps) into unloaded regions without
/// falling back to a full-session load.
///
/// Offsets are in the same index space as `load_provider_messages_paginated`
/// for the given provider (pre-merge for claude, post-merge otherwise).
#[tauri::command]
pub async fn get_provider_message_offset(
    provider: String,
    session_path: String,
    message_uuid: String,
    exclude_sidechain: Option<bool>,
) -> Result<Option<usize>, String> {
    if provider == "claude" {
        return crate::commands::session::get_session_message_offset(
            session_path,
            message_uuid,
            exclude_sidechain,
        );
    }

    let messages = load_non_claude_messages(&provider, &session_path)?;
    let mut merged = merge_tool_execution_messages(messages);
    if exclude_sidechain.unwrap_or(false) {
        merged.retain(|m| !m.is_sidechain.unwrap_or(false));
    }
    Ok(merged.iter().rev().position(|m| m.uuid == message_uuid))
}

/// Result cap handed to providers whose `search` takes no filters.
///
/// Those providers keep `max_results` matches and the filters are only applied
/// afterwards, so a narrowed search (one project, one message type, a date
/// range in the past) would find nothing once `max_results` other messages
/// match the query. Claude and Codex take the filters themselves and narrow
/// before they cap; the rest get a much larger cap whenever a filter is
/// active, and the final truncate still bounds what is returned.
const FILTERED_PROVIDER_LIMIT: usize = 20_000;

fn provider_search_limit(max_results: usize, filters: &Value) -> usize {
    if crate::commands::session::has_active_filters(filters) {
        max_results.max(FILTERED_PROVIDER_LIMIT)
    } else {
        max_results
    }
}

/// Providers whose hits carry a `project_path`.
const PATH_REPORTING_PROVIDERS: [&str; 3] = ["claude", "codex", "copilot"];

/// Leaves out the providers a `projectPaths` filter would empty anyway: a hit
/// without a `project_path` never passes it, so searching those stores (with
/// the widened cap) only costs time and delays a stop request.
fn drop_providers_without_paths(providers: &mut Vec<String>, filters: &Value) {
    if crate::commands::session::has_project_paths_filter(filters) {
        providers.retain(|p| PATH_REPORTING_PROVIDERS.contains(&p.as_str()));
    }
}

/// Search across all (or selected) providers
///
/// `cancel_group` / `cancel_seq` work as in `search_messages`: the token is
/// registered once here, every Claude root shares it, and the search stops
/// with `Err(SEARCH_CANCELLED)` after the stage in which it went stale.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn search_all_providers(
    claude_path: Option<String>,
    query: String,
    active_providers: Option<Vec<String>>,
    wsl_providers: Option<Vec<String>>,
    filters: Option<Value>,
    limit: Option<usize>,
    custom_claude_paths: Option<Vec<CustomClaudePathParam>>,
    wsl_enabled: Option<bool>,
    wsl_excluded_distros: Option<Vec<String>>,
    cancel_group: Option<String>,
    cancel_seq: Option<u64>,
) -> Result<Vec<ClaudeMessage>, String> {
    let cancel = SearchCancelToken::begin(cancel_group.as_deref(), cancel_seq);
    ensure_search_active(cancel.as_ref())?;
    let max_results = limit.unwrap_or(100);
    let search_filters =
        filters.unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::default()));
    crate::commands::session::validate_search_filters(&search_filters)?;
    let provider_limit = provider_search_limit(max_results, &search_filters);

    let mut providers_to_search = active_providers.unwrap_or_else(|| {
        vec![
            "claude".to_string(),
            "codex".to_string(),
            "continue".to_string(),
            "pearai".to_string(),
            "copilot".to_string(),
            "gemini".to_string(),
            "goose".to_string(),
            "grok".to_string(),
            "kilo".to_string(),
            "kimi".to_string(),
            "forgecode".to_string(),
            "opencode".to_string(),
            "openinterpreter".to_string(),
            "pi".to_string(),
            "ompi".to_string(),
            "qwen".to_string(),
            "cline".to_string(),
            "crush".to_string(),
            "cursor".to_string(),
            "cursor-agent".to_string(),
            "aider".to_string(),
            "amazonq".to_string(),
            "antigravity".to_string(),
            "codebuddy".to_string(),
            "kiro".to_string(),
            "llm".to_string(),
            "zed".to_string(),
            "openhands".to_string(),
            "trae".to_string(),
            "vibe".to_string(),
            "zcode".to_string(),
        ]
    });
    drop_providers_without_paths(&mut providers_to_search, &search_filters);
    // Native loaders use the full active provider selection. WSL loaders use
    // only providers with explicit UNC-path support, so a mixed selection such
    // as ["claude", "codex"] keeps native Codex search while routing only
    // Claude to WSL.
    let wsl_search_providers =
        select_wsl_search_providers(&providers_to_search, wsl_providers.as_deref());

    let mut all_results = Vec::new();

    // Claude
    if providers_to_search.iter().any(|p| p == "claude") {
        let claude_base = claude_path.or_else(providers::claude::get_base_path);
        if let Some(base) = claude_base {
            match search_messages_with_cancel(
                base,
                query.clone(),
                search_filters.clone(),
                Some(max_results),
                cancel.clone(),
            )
            .await
            {
                Ok(mut results) => {
                    for m in &mut results {
                        if m.provider.is_none() {
                            m.provider = Some("claude".to_string());
                        }
                    }
                    all_results.extend(results);
                }
                Err(e) if e == SEARCH_CANCELLED => return Err(e),
                Err(e) => {
                    log::warn!("Claude search failed: {e}");
                }
            }
        }

        // Claude search (custom paths)
        if let Some(ref custom_paths) = custom_claude_paths {
            for custom in custom_paths {
                let custom_base = std::path::PathBuf::from(&custom.path);
                if crate::utils::validate_custom_claude_path(&custom_base).is_err() {
                    continue;
                }
                match search_messages_with_cancel(
                    custom.path.clone(),
                    query.clone(),
                    search_filters.clone(),
                    Some(max_results),
                    cancel.clone(),
                )
                .await
                {
                    Ok(mut results) => {
                        for m in &mut results {
                            if m.provider.is_none() {
                                m.provider = Some("claude".to_string());
                            }
                        }
                        all_results.extend(results);
                    }
                    Err(e) if e == SEARCH_CANCELLED => return Err(e),
                    Err(e) => {
                        log::warn!("Custom Claude path search failed ({}): {e}", custom.path);
                    }
                }
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Codex
    if providers_to_search.iter().any(|p| p == "codex") {
        match providers::codex::search(&query, max_results, &search_filters) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Codex search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Continue.dev
    if providers_to_search.iter().any(|p| p == "continue") {
        match providers::continue_dev::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Continue search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // PearAI
    if providers_to_search.iter().any(|p| p == "pearai") {
        match providers::pearai::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("PearAI search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Gemini
    if providers_to_search.iter().any(|p| p == "gemini") {
        match providers::gemini::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Gemini search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Goose
    if providers_to_search.iter().any(|p| p == "goose") {
        match providers::goose::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Goose search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Grok
    if providers_to_search.iter().any(|p| p == "grok") {
        match providers::grok::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Grok search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Kimi
    if providers_to_search.iter().any(|p| p == "kimi") {
        match providers::kimi::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Kimi search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Mistral Vibe
    if providers_to_search.iter().any(|p| p == "vibe") {
        match providers::vibe::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Vibe search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // ForgeCode
    if providers_to_search.iter().any(|p| p == "forgecode") {
        match providers::forgecode::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("ForgeCode search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Kilo Code
    if providers_to_search.iter().any(|p| p == "kilo") {
        match providers::kilo::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Kilo search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // OpenCode
    if providers_to_search.iter().any(|p| p == "opencode") {
        match providers::opencode::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("OpenCode search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Open Interpreter
    if providers_to_search.iter().any(|p| p == "openinterpreter") {
        match providers::openinterpreter::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Open Interpreter search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Pi
    if providers_to_search.iter().any(|p| p == "pi") {
        match providers::pi::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Pi search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // oh-my-pi
    if providers_to_search.iter().any(|p| p == "ompi") {
        match providers::ompi::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("oh-my-pi search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Z Code
    if providers_to_search.iter().any(|p| p == "zcode") {
        match providers::zcode::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Z Code search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Qwen Code
    if providers_to_search.iter().any(|p| p == "qwen") {
        match providers::qwen::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Qwen search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Cline
    if providers_to_search.iter().any(|p| p == "cline") {
        match providers::cline::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Cline search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Crush
    if providers_to_search.iter().any(|p| p == "crush") {
        match providers::crush::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Crush search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Cursor
    if providers_to_search.iter().any(|p| p == "cursor") {
        match providers::cursor::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Cursor search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Cursor Agent
    if providers_to_search.iter().any(|p| p == "cursor-agent") {
        match providers::cursor_agent::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Cursor Agent search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Aider
    if providers_to_search.iter().any(|p| p == "aider") {
        match providers::aider::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Aider search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Amazon Q Developer CLI
    if providers_to_search.iter().any(|p| p == "amazonq") {
        match providers::amazon_q::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Amazon Q search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Antigravity
    if providers_to_search.iter().any(|p| p == "antigravity") {
        match providers::antigravity::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Antigravity search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // CodeBuddy
    if providers_to_search.iter().any(|p| p == "codebuddy") {
        match providers::codebuddy::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("CodeBuddy search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;
    // Kiro
    if providers_to_search.iter().any(|p| p == "kiro") {
        match providers::kiro::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Kiro search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // llm (Simon Willison)
    if providers_to_search.iter().any(|p| p == "llm") {
        match providers::llm::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("llm search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Zed
    if providers_to_search.iter().any(|p| p == "zed") {
        match providers::zed::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Zed search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // OpenHands
    if providers_to_search.iter().any(|p| p == "openhands") {
        match providers::openhands::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("OpenHands search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Trae IDE
    if providers_to_search.iter().any(|p| p == "trae") {
        match providers::trae::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Trae search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // Unified GitHub Copilot search (CLI + Desktop + VS Code Copilot Chat).
    if providers_to_search.iter().any(|p| p == "copilot") {
        match providers::copilot::search(&query, provider_limit) {
            Ok(results) => all_results.extend(results),
            Err(e) => {
                log::warn!("Copilot search failed: {e}");
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    // WSL search
    if wsl_enabled.unwrap_or(false) && !wsl_search_providers.is_empty() {
        let excluded = wsl_excluded_distros.unwrap_or_default();

        for (distro, home_path) in resolve_active_wsl_distros(&excluded) {
            if wsl_search_providers.iter().any(|p| p == "claude") {
                let claude_linux_path = home_path.join(".claude");
                if let Some(unc_path) =
                    crate::wsl::resolve_wsl_provider_path(&distro.name, &claude_linux_path)
                {
                    let unc_str = unc_path.to_string_lossy().to_string();
                    match search_messages_with_cancel(
                        unc_str,
                        query.clone(),
                        search_filters.clone(),
                        Some(max_results),
                        cancel.clone(),
                    )
                    .await
                    {
                        Ok(mut results) => {
                            for m in &mut results {
                                if m.provider.is_none() {
                                    m.provider = Some("claude".to_string());
                                }
                            }
                            all_results.extend(results);
                        }
                        Err(e) if e == SEARCH_CANCELLED => return Err(e),
                        Err(e) => {
                            log::warn!("WSL Claude search failed for '{}': {e}", distro.name);
                        }
                    }
                }
            }

            if wsl_search_providers.iter().any(|p| p == "copilot") {
                let copilot_linux_path = home_path.join(".copilot");
                let copilot_base =
                    crate::wsl::resolve_wsl_provider_path(&distro.name, &copilot_linux_path)
                        .map(|p| p.to_string_lossy().to_string());

                let vscode_bases: Vec<(std::path::PathBuf, &'static str)> =
                    wsl_vscode_user_data_paths(&home_path)
                        .into_iter()
                        .filter_map(|(linux_path, editor_label)| {
                            crate::wsl::resolve_wsl_provider_path(&distro.name, &linux_path)
                                .map(|unc| (unc, editor_label))
                        })
                        .collect();

                let canonical_index = select_wsl_vscode_base_index(&vscode_bases);
                let canonical_vscode = canonical_index.map(|idx| vscode_bases[idx].0.clone());
                if copilot_base.is_some() || canonical_vscode.is_some() {
                    match providers::copilot::search_from_paths(
                        copilot_base.as_deref(),
                        canonical_vscode.as_deref(),
                        &query,
                        provider_limit,
                    ) {
                        Ok(results) => all_results.extend(results),
                        Err(e) => {
                            log::warn!("WSL Copilot search failed for '{}': {e}", distro.name);
                        }
                    }
                }

                for (idx, (unc_path, editor_label)) in vscode_bases.into_iter().enumerate() {
                    if Some(idx) == canonical_index {
                        continue;
                    }
                    match providers::copilot::search_from_paths(
                        None,
                        Some(unc_path.as_path()),
                        &query,
                        provider_limit,
                    ) {
                        Ok(results) => all_results.extend(results),
                        Err(e) => {
                            log::warn!(
                                "WSL Copilot ({editor_label}) search failed for '{}': {e}",
                                distro.name
                            );
                        }
                    }
                }
            }
        }
    }
    ensure_search_active(cancel.as_ref())?;

    all_results = crate::commands::session::apply_search_filters(all_results, &search_filters);

    // Prefer the user's matching prompts, then displayable assistant text,
    // while preserving tool-only matches after conversational results.
    let query_lower = query.to_lowercase();
    all_results.sort_by(|a, b| compare_global_search_results(a, b, &query_lower));
    all_results.truncate(max_results);

    Ok(all_results)
}

/// Resolve active (non-excluded) WSL distros with their home paths.
fn resolve_active_wsl_distros(excluded: &[String]) -> Vec<(crate::wsl::WslDistro, PathBuf)> {
    let distros = crate::wsl::detect_distros();
    let mut result = Vec::new();
    for distro in distros {
        if excluded.contains(&distro.name) {
            continue;
        }

        match crate::wsl::resolve_home_path(&distro.name) {
            Ok(home) => result.push((distro, home)),
            Err(e) => {
                log::warn!("WSL: Could not resolve home for '{}': {e}", distro.name);
            }
        }
    }
    result
}

fn wsl_vscode_user_data_paths(home_path: &Path) -> Vec<(PathBuf, &'static str)> {
    vec![
        (home_path.join(".vscode-server/data/User"), "VS Code Server"),
        (
            home_path.join(".vscode-server-insiders/data/User"),
            "VS Code Insiders Server",
        ),
        (
            home_path.join(".vscodium-server/data/User"),
            "VSCodium Server",
        ),
    ]
}

fn select_wsl_vscode_base_index(bases: &[(PathBuf, &'static str)]) -> Option<usize> {
    bases
        .iter()
        .position(|(_, label)| *label == "VS Code Server")
        .or_else(|| (!bases.is_empty()).then_some(0))
}

/// Merge adjacent tool execution messages into display-friendly message groups.
fn merge_tool_execution_messages(messages: Vec<ClaudeMessage>) -> Vec<ClaudeMessage> {
    let mut merged: Vec<ClaudeMessage> = Vec::with_capacity(messages.len());

    for msg in messages {
        if msg.message_type != "user" {
            merged.push(msg);
            continue;
        }

        let Some(content_arr) = msg.content.as_ref().and_then(Value::as_array) else {
            merged.push(msg);
            continue;
        };

        let mut saw_tool_result = false;
        let mut remaining_blocks: Vec<Value> = Vec::with_capacity(content_arr.len());

        for block in content_arr {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                remaining_blocks.push(block.clone());
                continue;
            }

            saw_tool_result = true;
            let Some(tool_use_id) = block.get("tool_use_id").and_then(Value::as_str) else {
                remaining_blocks.push(block.clone());
                continue;
            };

            let mut merged_this_result = false;
            for prev in merged.iter_mut().rev() {
                if has_matching_tool_use(prev, tool_use_id) {
                    append_content_block(prev, block.clone());
                    merged_this_result = true;
                    break;
                }
            }

            if !merged_this_result {
                remaining_blocks.push(block.clone());
            }
        }

        if !saw_tool_result {
            merged.push(msg);
            continue;
        }

        if !remaining_blocks.is_empty() {
            let mut remaining_msg = msg;
            remaining_msg.content = Some(Value::Array(remaining_blocks));
            merged.push(remaining_msg);
        }
    }

    merged
}

/// Return whether two messages belong to the same tool execution.
fn has_matching_tool_use(msg: &ClaudeMessage, tool_use_id: &str) -> bool {
    if msg.message_type != "assistant" {
        return false;
    }

    let Some(arr) = msg.content.as_ref().and_then(Value::as_array) else {
        return false;
    };
    arr.iter().any(|item| {
        item.get("type").and_then(Value::as_str) == Some("tool_use")
            && item.get("id").and_then(Value::as_str) == Some(tool_use_id)
    })
}

/// Append a content block to a message content array.
fn append_content_block(msg: &mut ClaudeMessage, block: Value) {
    match &mut msg.content {
        Some(Value::Array(arr)) => arr.push(block),
        _ => msg.content = Some(Value::Array(vec![block])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_search_limit_is_unchanged_without_an_active_filter() {
        // Values the filters read as "no restriction" must not widen the cap.
        for filters in [
            serde_json::json!({}),
            serde_json::json!(null),
            serde_json::json!({ "dateRange": null }),
            serde_json::json!({ "messageType": "all" }),
            serde_json::json!({ "projects": [], "projectPaths": [] }),
            serde_json::json!({ "hasToolCalls": null }),
        ] {
            assert_eq!(provider_search_limit(250, &filters), 250, "{filters}");
        }
    }

    #[test]
    fn a_path_filter_searches_only_providers_that_report_paths() {
        let all = || ["claude", "codex", "gemini", "copilot", "opencode"].map(String::from);
        for (filters, expected) in [
            (
                serde_json::json!({ "projectPaths": ["codex:///work/app"] }),
                vec!["claude", "codex", "copilot"],
            ),
            (
                serde_json::json!({ "projectPaths": [] }),
                all().iter().map(String::as_str).collect(),
            ),
            (
                serde_json::json!({ "projects": ["app"] }),
                all().iter().map(String::as_str).collect(),
            ),
            (
                serde_json::json!({}),
                all().iter().map(String::as_str).collect(),
            ),
        ] {
            let mut providers = all().to_vec();
            drop_providers_without_paths(&mut providers, &filters);
            assert_eq!(providers, expected, "{filters}");
        }
    }

    #[test]
    fn provider_search_limit_widens_when_any_filter_is_active() {
        for filters in [
            serde_json::json!({
                "dateRange": ["2026-09-01T00:00:00.000Z", "2026-09-30T23:59:59.999Z"]
            }),
            serde_json::json!({ "messageType": "user" }),
            serde_json::json!({ "projects": ["app"] }),
            serde_json::json!({ "projectPaths": ["copilot://x"] }),
            // `false` drops messages as `true` does.
            serde_json::json!({ "hasToolCalls": false }),
            serde_json::json!({ "hasErrors": true }),
            serde_json::json!({ "hasFileChanges": true }),
        ] {
            assert_eq!(
                provider_search_limit(250, &filters),
                FILTERED_PROVIDER_LIMIT,
                "{filters}"
            );
        }
        // A caller asking for more than the widened cap keeps its own number.
        assert_eq!(
            provider_search_limit(
                FILTERED_PROVIDER_LIMIT + 5,
                &serde_json::json!({ "messageType": "user" })
            ),
            FILTERED_PROVIDER_LIMIT + 5
        );
    }

    /// A provider whose search takes no filters stops at its cap before the
    /// filters run, so a narrowed search must not find less than there is.
    #[tokio::test]
    #[serial_test::serial]
    async fn search_filters_apply_before_the_provider_cap() {
        let home = crate::test_utils::SandboxHome::new();
        let copilot_home = home.path().join(".copilot");
        let previous = std::env::var_os("COPILOT_CLI_HOME");
        std::env::set_var("COPILOT_CLI_HOME", &copilot_home);
        for (id, cwd) in [("sa", "/work/client-a/app"), ("sb", "/work/client-b/app")] {
            let dir = copilot_home.join("session-state").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            let events = [
                serde_json::json!({ "type": "session.start", "timestamp": "2026-01-01T00:00:00.000Z",
                    "data": { "sessionId": id, "context": { "cwd": cwd } } }),
                serde_json::json!({ "type": "assistant.message", "timestamp": "2026-01-01T00:00:01.000Z",
                    "data": { "messageId": "m1", "content": "needle answer" } }),
                serde_json::json!({ "type": "user.message", "timestamp": "2026-01-01T00:00:02.000Z",
                    "data": { "content": "needle question" } }),
            ]
            .map(|event| event.to_string());
            std::fs::write(dir.join("events.jsonl"), events.join("\n")).unwrap();
        }
        let search = |filters: Value| {
            search_all_providers(
                None,
                "needle".to_string(),
                Some(vec!["copilot".to_string()]),
                None,
                Some(filters),
                Some(1),
                None,
                Some(false),
                None,
                None,
                None,
            )
        };

        let by_type = search(serde_json::json!({ "messageType": "user" })).await;
        let projects = providers::copilot::scan_projects().unwrap();
        let mut by_project = Vec::new();
        for project in &projects {
            let hits = search(serde_json::json!({ "projectPaths": [project.path] })).await;
            by_project.push((project.path.clone(), hits));
        }
        match previous {
            Some(value) => std::env::set_var("COPILOT_CLI_HOME", value),
            None => std::env::remove_var("COPILOT_CLI_HOME"),
        }

        let by_type = by_type.unwrap();
        assert_eq!(by_type.len(), 1, "the assistant match filled the cap");
        assert_eq!(by_type[0].message_type, "user");
        assert_eq!(by_project.len(), 2);
        for (path, hits) in by_project {
            let hits = hits.unwrap();
            assert_eq!(hits.len(), 1, "the other project filled the cap");
            assert_eq!(hits[0].project_path.as_ref(), Some(&path));
        }
    }

    #[tokio::test]
    async fn load_provider_session_by_path_rejects_providers_without_a_lookup() {
        let result = load_provider_session_by_path(
            "codex".to_string(),
            "/tmp".to_string(),
            "/tmp/a.jsonl".to_string(),
            None,
        )
        .await;

        assert!(result.unwrap_err().contains("not supported"));
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn opening_a_session_whose_file_is_gone_says_so() {
        // Some providers look under the home folder.
        let _home = crate::test_utils::SandboxHome::new();
        let temp = tempfile::TempDir::new().unwrap();
        let open = |provider: &str, path: String| {
            load_provider_messages_paginated(provider.to_string(), path, None, None, None)
        };
        let gone = temp.path().join("gone.jsonl").to_string_lossy().to_string();
        for provider in ["claude", "vibe"] {
            assert_eq!(
                open(provider, gone.clone()).await.err(),
                Some(format!("Session file not found: {gone}")),
                "{provider}"
            );
        }

        // Another failure keeps its own message, as does a provider id.
        let folder = temp.path().to_string_lossy().to_string();
        for path in [
            folder.clone(),
            format!("{folder}#agent=a"),
            "kilo://p/s".into(),
        ] {
            let error = open("claude", path.clone()).await.err().unwrap();
            assert!(!error.starts_with("Session file not found"), "{path}");
        }
    }

    #[test]
    fn select_wsl_search_providers_separates_native_and_wsl_sources() {
        let active_providers = vec!["claude".to_string(), "codex".to_string()];
        let requested_wsl_providers = vec!["claude".to_string(), "codex".to_string()];

        assert_eq!(
            select_wsl_search_providers(&active_providers, Some(&requested_wsl_providers),),
            vec!["claude"]
        );
        assert_eq!(
            select_wsl_search_providers(&active_providers, None),
            vec!["claude"]
        );
        assert_eq!(
            select_wsl_search_providers(&active_providers, Some(&["codex".to_string()])),
            Vec::<String>::new()
        );
    }

    /// Create a normalized message value for merged tool output.
    fn make_message(message_type: &str, content: Value) -> ClaudeMessage {
        ClaudeMessage {
            uuid: format!("{message_type}-id"),
            parent_uuid: None,
            session_id: "session-1".to_string(),
            timestamp: "2026-02-19T12:00:00Z".to_string(),
            message_type: message_type.to_string(),
            content: Some(content),
            project_name: None,
            project_path: None,
            tool_use: None,
            tool_use_result: None,
            is_sidechain: None,
            usage: None,
            role: Some(message_type.to_string()),
            model: None,
            stop_reason: None,
            cost_usd: None,
            duration_ms: None,
            message_id: None,
            snapshot: None,
            is_snapshot_update: None,
            data: None,
            tool_use_id: None,
            parent_tool_use_id: None,
            operation: None,
            subtype: None,
            level: None,
            hook_count: None,
            hook_infos: None,
            stop_reason_system: None,
            prevented_continuation: None,
            compact_metadata: None,
            microcompact_metadata: None,
            is_compact_summary: None,
            provider: Some("claude".to_string()),
            effort: None,
        }
    }

    fn make_message_with_uuid(uuid: &str, message_type: &str, content: Value) -> ClaudeMessage {
        let mut msg = make_message(message_type, content);
        msg.uuid = uuid.to_string();
        msg
    }

    #[test]
    fn global_search_ranking_prefers_conversation_roles_over_tool_matches() {
        let mut user = make_message_with_uuid(
            "user-text",
            "user",
            serde_json::json!([{ "type": "text", "text": "wallpaper prompt" }]),
        );
        user.timestamp = "2026-02-19T10:00:00Z".to_string();

        let mut assistant = make_message_with_uuid(
            "assistant-text",
            "assistant",
            serde_json::json!([{ "type": "text", "text": "wallpaper answer" }]),
        );
        assistant.timestamp = "2026-02-19T11:00:00Z".to_string();

        let mut tool = make_message_with_uuid(
            "tool-match",
            "assistant",
            serde_json::json!([{
                "type": "tool_use",
                "name": "Bash",
                "input": { "command": "rg wallpaper" }
            }]),
        );
        tool.timestamp = "2026-02-19T12:00:00Z".to_string();

        let mut results = [tool, assistant, user];
        results.sort_by(|a, b| compare_global_search_results(a, b, "wallpaper"));

        assert_eq!(
            results
                .iter()
                .map(|message| message.uuid.as_str())
                .collect::<Vec<_>>(),
            vec!["user-text", "assistant-text", "tool-match"]
        );
    }

    #[test]
    fn paginate_chat_style_returns_newest_window_first() {
        let messages: Vec<ClaudeMessage> = (1..=5)
            .map(|i| {
                make_message_with_uuid(
                    &format!("uuid-{i}"),
                    "user",
                    serde_json::json!(format!("Message {i}")),
                )
            })
            .collect();

        // offset 0 → newest two, chronological order preserved
        let page = paginate_messages_chat_style(messages.clone(), 0, 2);
        assert_eq!(page.total_count, 5);
        assert_eq!(
            page.messages
                .iter()
                .map(|m| m.uuid.as_str())
                .collect::<Vec<_>>(),
            vec!["uuid-4", "uuid-5"]
        );
        assert!(page.has_more);
        assert_eq!(page.next_offset, 2);

        // walking backwards with next_offset
        let page2 = paginate_messages_chat_style(messages.clone(), page.next_offset, 2);
        assert_eq!(
            page2
                .messages
                .iter()
                .map(|m| m.uuid.as_str())
                .collect::<Vec<_>>(),
            vec!["uuid-2", "uuid-3"]
        );
        assert!(page2.has_more);

        // final partial page
        let page3 = paginate_messages_chat_style(messages.clone(), page2.next_offset, 2);
        assert_eq!(
            page3
                .messages
                .iter()
                .map(|m| m.uuid.as_str())
                .collect::<Vec<_>>(),
            vec!["uuid-1"]
        );
        assert!(!page3.has_more);
        assert_eq!(page3.next_offset, 5);

        // offset beyond the end → empty, no more
        let past_end = paginate_messages_chat_style(messages, 10, 2);
        assert!(past_end.messages.is_empty());
        assert!(!past_end.has_more);
        assert_eq!(past_end.total_count, 5);
    }

    #[test]
    fn paginate_chat_style_empty_input() {
        let page = paginate_messages_chat_style(vec![], 0, 100);
        assert!(page.messages.is_empty());
        assert_eq!(page.total_count, 0);
        assert!(!page.has_more);
        assert_eq!(page.next_offset, 0);
    }

    #[tokio::test]
    async fn load_provider_messages_paginated_claude_merges_within_window() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let file_path = temp_dir.path().join("session.jsonl");
        let content = concat!(
            r#"{"uuid":"uuid-a","sessionId":"s1","timestamp":"2025-06-26T10:00:00Z","type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"call_1","name":"Bash","input":{"command":"pwd"}}]}}"#,
            "\n",
            r#"{"uuid":"uuid-b","sessionId":"s1","timestamp":"2025-06-26T10:00:01Z","type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"call_1","content":"ok"}]}}"#,
            "\n",
            r#"{"uuid":"uuid-c","sessionId":"s1","timestamp":"2025-06-26T10:00:02Z","type":"user","message":{"role":"user","content":"trailing question"}}"#,
            "\n",
        );
        std::fs::write(&file_path, content).unwrap();
        let path = file_path.to_string_lossy().to_string();

        // Full window: tool_result folds into the assistant message.
        let full =
            load_provider_messages_paginated("claude".into(), path.clone(), None, None, None)
                .await
                .unwrap();
        assert_eq!(full.total_count, 3); // pre-merge space
        assert_eq!(full.messages.len(), 2); // merged for display
        assert_eq!(full.messages[0].uuid, "uuid-a");
        assert!(full.messages[0]
            .content
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|arr| arr
                .iter()
                .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))));
        assert!(full
            .messages
            .iter()
            .all(|m| m.provider.as_deref() == Some("claude")));

        // Window that cuts between tool_use and tool_result: the orphan
        // tool_result stays a standalone message (boundary artifact).
        let window =
            load_provider_messages_paginated("claude".into(), path, Some(0), Some(2), None)
                .await
                .unwrap();
        assert_eq!(window.total_count, 3);
        assert_eq!(window.messages.len(), 2);
        assert_eq!(window.messages[0].uuid, "uuid-b");
        assert!(window.has_more);
        assert_eq!(window.next_offset, 2);
    }

    #[tokio::test]
    async fn get_provider_message_offset_claude_matches_pagination_space() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let file_path = temp_dir.path().join("session.jsonl");
        let mut content = String::new();
        for i in 1..=4 {
            content.push_str(&format!(
                r#"{{"uuid":"uuid-{i}","sessionId":"s1","timestamp":"2025-06-26T10:00:0{i}Z","type":"user","message":{{"role":"user","content":"m{i}"}}}}{}"#,
                "\n"
            ));
        }
        std::fs::write(&file_path, &content).unwrap();
        let path = file_path.to_string_lossy().to_string();

        let offset =
            get_provider_message_offset("claude".into(), path.clone(), "uuid-2".into(), None)
                .await
                .unwrap();
        assert_eq!(offset, Some(2));

        // limit = offset + 1 loads a window containing the target
        let page = load_provider_messages_paginated(
            "claude".into(),
            path.clone(),
            Some(0),
            Some(offset.unwrap() + 1),
            None,
        )
        .await
        .unwrap();
        assert!(page.messages.iter().any(|m| m.uuid == "uuid-2"));

        let missing = get_provider_message_offset("claude".into(), path, "nope".into(), None)
            .await
            .unwrap();
        assert_eq!(missing, None);
    }

    #[test]
    fn select_wsl_vscode_base_prefers_stable_but_preserves_fallback() {
        let insiders_only = vec![(
            PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\.vscode-server-insiders\data\User"),
            "VS Code Insiders Server",
        )];
        assert_eq!(select_wsl_vscode_base_index(&insiders_only), Some(0));

        let all_roots = vec![
            (
                PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\.vscode-server-insiders\data\User"),
                "VS Code Insiders Server",
            ),
            (
                PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\.vscode-server\data\User"),
                "VS Code Server",
            ),
        ];
        assert_eq!(select_wsl_vscode_base_index(&all_roots), Some(1));
        assert_eq!(select_wsl_vscode_base_index(&[]), None);
    }

    #[test]
    /// Merge a tool result message into the previous tool-use message when possible.
    fn merge_tool_result_into_previous_tool_use_message() {
        let tool_use = make_message(
            "assistant",
            serde_json::json!([{
                "type": "tool_use",
                "id": "call_123",
                "name": "Bash",
                "input": { "command": "pwd" }
            }]),
        );
        let tool_result = make_message(
            "user",
            serde_json::json!([{
                "type": "tool_result",
                "tool_use_id": "call_123",
                "content": "ok"
            }]),
        );

        let merged = merge_tool_execution_messages(vec![tool_use, tool_result]);
        assert_eq!(merged.len(), 1);
        let arr = merged[0]
            .content
            .as_ref()
            .and_then(Value::as_array)
            .expect("merged content should be array");
        assert_eq!(arr.len(), 2);
        assert_eq!(
            arr[1].get("type").and_then(Value::as_str),
            Some("tool_result")
        );
    }

    #[test]
    /// Split and merge multiple tool results from a single provider message.
    fn merge_multiple_tool_results_from_single_message() {
        let tool_use = make_message(
            "assistant",
            serde_json::json!([
                {
                    "type": "tool_use",
                    "id": "call_1",
                    "name": "Bash",
                    "input": { "command": "pwd" }
                },
                {
                    "type": "tool_use",
                    "id": "call_2",
                    "name": "Bash",
                    "input": { "command": "ls" }
                }
            ]),
        );
        let tool_result = make_message(
            "user",
            serde_json::json!([
                {
                    "type": "tool_result",
                    "tool_use_id": "call_1",
                    "content": "ok-1"
                },
                {
                    "type": "tool_result",
                    "tool_use_id": "call_2",
                    "content": "ok-2"
                }
            ]),
        );

        let merged = merge_tool_execution_messages(vec![tool_use, tool_result]);
        assert_eq!(merged.len(), 1);
        let arr = merged[0]
            .content
            .as_ref()
            .and_then(Value::as_array)
            .expect("merged content should be array");
        assert_eq!(arr.len(), 4);
    }

    #[test]
    /// Verify partial merging preserves unmerged and non-tool content.
    fn partial_merge_preserves_unmerged_and_non_tool_content() {
        let tool_use = make_message(
            "assistant",
            serde_json::json!([{
                "type": "tool_use",
                "id": "call_1",
                "name": "Bash",
                "input": { "command": "pwd" }
            }]),
        );
        let mixed_user = make_message(
            "user",
            serde_json::json!([
                { "type": "text", "text": "prefix" },
                { "type": "tool_result", "tool_use_id": "call_1", "content": "ok-1" },
                { "type": "tool_result", "tool_use_id": "missing_call", "content": "keep-me" },
                { "type": "text", "text": "suffix" }
            ]),
        );

        let merged = merge_tool_execution_messages(vec![tool_use, mixed_user]);
        assert_eq!(merged.len(), 2);

        let assistant_blocks = merged[0]
            .content
            .as_ref()
            .and_then(Value::as_array)
            .expect("assistant blocks should be array");
        assert_eq!(assistant_blocks.len(), 2);
        assert_eq!(
            assistant_blocks[1]
                .get("tool_use_id")
                .and_then(Value::as_str),
            Some("call_1")
        );

        let remaining_user_blocks = merged[1]
            .content
            .as_ref()
            .and_then(Value::as_array)
            .expect("remaining user blocks should be array");
        assert_eq!(remaining_user_blocks.len(), 3);
        assert_eq!(
            remaining_user_blocks[0].get("type").and_then(Value::as_str),
            Some("text")
        );
        assert_eq!(
            remaining_user_blocks[1]
                .get("tool_use_id")
                .and_then(Value::as_str),
            Some("missing_call")
        );
        assert_eq!(
            remaining_user_blocks[2].get("type").and_then(Value::as_str),
            Some("text")
        );
    }
}

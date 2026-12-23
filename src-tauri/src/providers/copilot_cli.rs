//! GitHub Copilot CLI provider (`~/.copilot/`).
//!
//! The newer agentic Copilot CLI keeps one directory per session under
//! `~/.copilot/session-state/<sessionId>/`. The relevant file is
//! `events.jsonl`, an append-only stream of typed events:
//!
//! * `session.start` / `session.resume` — carry `data.context.cwd`,
//!   `data.copilotVersion`, the session UUID, etc.
//! * `session.model_change` — `data.newModel`.
//! * `system.message` — system prompt (rendered as a system-level note).
//! * `user.message` — user prompt; `data.content` is the literal input,
//!   `data.transformedContent` is the wrapped version sent to the model
//!   (we skip it because it duplicates the prompt and bloats the view).
//! * `assistant.message` — assistant text plus `data.toolRequests[]`, each
//!   describing a tool call with `toolCallId`, `name`, `arguments`, and
//!   `data.reasoningText`.
//! * `tool.execution_start` — informational; we let the assistant message's
//!   `tool_use` block represent the call.
//! * `tool.execution_complete` — emitted as a `tool_result` block which is
//!   merged into the assistant message that owns the matching `toolCallId`
//!   (same trick as the Codex provider).
//!
//! Projects are virtual groupings keyed by `cwd`, mirroring the Codex
//! provider (`copilot-cli://<cwd>`).

use crate::models::{ClaudeMessage, ClaudeProject, ClaudeSession, TokenUsage};
use crate::providers::ProviderInfo;
use crate::utils::{build_provider_message, find_line_ranges, search_json_value_case_insensitive};
use chrono::{DateTime, Utc};
use memmap2::Mmap;
use once_cell::sync::Lazy;
use rayon::prelude::*;
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;
use walkdir::WalkDir;

/// Public provider id stamped on every project/session/message regardless of
/// `ClientKind`. The CLI and Desktop variants are distinguished by the
/// per-session `entrypoint` field instead.
const PROVIDER_ID: &str = "copilot";

/// Differentiates sessions that share `~/.copilot/session-state/` between the
/// terminal Copilot CLI (`github/cli`) and the Copilot Desktop app
/// (`github/autopilot`). Recorded in `<sessionDir>/workspace.yaml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientKind {
    /// Terminal Copilot CLI, or legacy session with no `workspace.yaml`.
    Cli,
    /// Copilot Desktop app (`client_name: github/autopilot`).
    Desktop,
}

impl ClientKind {
    /// Top-level provider id is unified for both kinds — disambiguation lives
    /// in the per-session `entrypoint` field.
    pub fn provider_id(self) -> &'static str {
        PROVIDER_ID
    }

    /// Entrypoint tag that the frontend's source filter (CLI / VS Code /
    /// Desktop) uses to bucket sessions inside the unified Copilot provider.
    pub fn entrypoint(self) -> &'static str {
        match self {
            ClientKind::Cli => "copilot-cli",
            ClientKind::Desktop => "copilot-desktop",
        }
    }

    /// URL-scheme prefix used to encode `cwd` into the project `path` field.
    /// Kept distinct per kind so the back-end can route a stored project path
    /// back to the correct sub-scanner without re-reading workspace.yaml.
    pub fn project_scheme(self) -> &'static str {
        match self {
            ClientKind::Cli => "copilot-cli://",
            ClientKind::Desktop => "copilot-desktop://",
        }
    }
}

/// Detect a Copilot CLI installation.
pub fn detect() -> Option<ProviderInfo> {
    let base = get_base_path()?;
    let session_dir = Path::new(&base).join("session-state");
    let is_available = session_dir.is_dir();
    Some(ProviderInfo {
        id: PROVIDER_ID.to_string(),
        display_name: "Copilot CLI".to_string(),
        base_path: base,
        is_available,
    })
}

/// Detect a Copilot Desktop installation. Shares storage with the CLI under
/// `~/.copilot/`, so we report the same base path; the two are differentiated
/// per-session by `workspace.yaml::client_name`.
pub fn detect_desktop() -> Option<ProviderInfo> {
    let base = get_base_path()?;
    let session_dir = Path::new(&base).join("session-state");
    let is_available = session_dir.is_dir();
    Some(ProviderInfo {
        id: PROVIDER_ID.to_string(),
        display_name: "Copilot Desktop".to_string(),
        base_path: base,
        is_available,
    })
}

/// Resolve the Copilot CLI base directory.
///
/// Honours `$COPILOT_HOME`, the variable Copilot itself reads
/// (`process.env.COPILOT_HOME ?? join(homedir(), ".copilot")`), then
/// `$COPILOT_CLI_HOME`, which this app read before. Each counts only if it
/// points to an existing directory; otherwise falls back to `~/.copilot`.
pub fn get_base_path() -> Option<String> {
    for key in ["COPILOT_HOME", "COPILOT_CLI_HOME"] {
        if let Ok(env) = std::env::var(key) {
            if Path::new(&env).is_dir() {
                return Some(env);
            }
        }
    }
    let home = crate::utils::home_dir()?;
    let candidate = home.join(".copilot");
    if candidate.is_dir() {
        Some(candidate.to_string_lossy().to_string())
    } else {
        None
    }
}

fn get_session_root() -> Result<PathBuf, String> {
    let base = get_base_path().ok_or_else(|| "Copilot CLI not found".to_string())?;
    Ok(Path::new(&base).join("session-state"))
}

fn get_session_root_from_base(base_path: &str) -> PathBuf {
    Path::new(base_path).join("session-state")
}

fn is_events_jsonl(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == "events.jsonl")
}

/// Reject session paths outside `~/.copilot/session-state/`.
fn validate_session_path(session_path: &Path, raw: &str) -> Result<PathBuf, String> {
    let canonical = session_path
        .canonicalize()
        .map_err(|e| format!("Failed to resolve session path: {e}"))?;
    let root = get_session_root()?
        .canonicalize()
        .map_err(|e| format!("Failed to resolve Copilot CLI session root: {e}"))?;
    if !canonical.starts_with(&root) {
        return Err(format!(
            "Session path is outside Copilot CLI session directory: {raw}"
        ));
    }
    Ok(canonical)
}

fn is_wsl_unc_path(path: &Path) -> bool {
    let path = path.to_string_lossy();
    path.starts_with(r"\\wsl.localhost\")
        || path.starts_with(r"\\wsl$\")
        || path.starts_with(r"\\?\UNC\wsl.localhost\")
        || path.starts_with(r"\\?\UNC\wsl$\")
}

fn validate_wsl_session_path(session_path: &Path, raw: &str) -> Result<PathBuf, String> {
    if !is_events_jsonl(session_path) {
        return Err(format!(
            "Copilot CLI session path must end with events.jsonl: {raw}"
        ));
    }

    let canonical = session_path
        .canonicalize()
        .map_err(|e| format!("Failed to resolve WSL Copilot CLI session path: {e}"))?;

    if !is_wsl_unc_path(&canonical) {
        return Err(format!(
            "Session path is outside Copilot CLI session directory: {raw}"
        ));
    }

    let path = canonical.to_string_lossy().replace('/', "\\");
    if !path.contains(r"\.copilot\session-state\") {
        return Err(format!(
            "WSL Copilot CLI session path is outside .copilot\\session-state: {raw}"
        ));
    }

    Ok(canonical)
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopilotProjectPath {
    base_path: String,
    cwd: String,
}

fn build_project_path(cwd: &str, base_path: Option<&str>, client: ClientKind) -> String {
    let scheme = client.project_scheme();
    match base_path {
        Some(base_path) => format!(
            "{scheme}{}",
            serde_json::to_string(&CopilotProjectPath {
                base_path: base_path.to_string(),
                cwd: cwd.to_string(),
            })
            .expect("CopilotProjectPath serialization cannot fail")
        ),
        None => format!("{scheme}{cwd}"),
    }
}

fn parse_project_path(project_path: &str) -> Result<(Option<String>, String, ClientKind), String> {
    let (value, client) = if let Some(rest) = project_path.strip_prefix("copilot-desktop://") {
        (rest, ClientKind::Desktop)
    } else if let Some(rest) = project_path.strip_prefix("copilot-cli://") {
        (rest, ClientKind::Cli)
    } else {
        // Tolerate raw cwd inputs by assuming CLI.
        (project_path, ClientKind::Cli)
    };
    if value.trim_start().starts_with('{') {
        let parsed: CopilotProjectPath = serde_json::from_str(value)
            .map_err(|e| format!("Invalid Copilot project path: {e}"))?;
        return Ok((Some(parsed.base_path), parsed.cwd, client));
    }
    Ok((None, value.to_string(), client))
}

/// Best-effort display name for a `copilot-cli://…` or `copilot-desktop://…`
/// project path.
///
/// Handles both the local form (`<scheme>://<cwd>`) and the WSL form
/// (`<scheme>://<JSON>`), returning the basename of the recorded `cwd`.
pub fn project_name_for_path(project_path: &str) -> Option<String> {
    let (_, cwd, _) = parse_project_path(project_path).ok()?;
    Path::new(&cwd)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .or_else(|| (!cwd.is_empty()).then_some(cwd))
}

/// Display name for a session `cwd` (its folder leaf, else the cwd itself) —
/// shared by scan and search.
fn project_name_for_cwd(cwd: &str) -> String {
    Path::new(cwd)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| cwd.to_string())
}

#[derive(Debug, Clone)]
struct SessionInfo {
    session_id: String,
    cwd: Option<String>,
    message_count: usize,
    first_message_time: String,
    last_message_time: String,
    last_modified: String,
    file_path: String,
    has_tool_use: bool,
    summary: Option<String>,
    client_kind: ClientKind,
}

/// Parsed subset of `<sessionDir>/workspace.yaml`.
///
/// Copilot writes a flat (key: value) YAML file alongside `events.jsonl` with
/// session metadata. We tolerate missing files and malformed lines because
/// only the `client_name`/`name` fields are load-bearing for routing/UI.
#[derive(Debug, Default)]
struct WorkspaceMetadata {
    client_name: Option<String>,
    name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SessionInfoCacheFreshness {
    events_mtime: SystemTime,
    workspace_mtime: Option<SystemTime>,
}

/// Parse a flat key:value YAML file. Quoted values are unquoted; we intentionally
/// do NOT handle nested mappings, anchors, multiline scalars, or escapes —
/// `workspace.yaml` only ever contains scalar fields.
fn parse_flat_yaml(input: &str) -> WorkspaceMetadata {
    let mut meta = WorkspaceMetadata::default();
    for line in input.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        // Strip matching outer quotes only.
        let value = if (value.starts_with('"') && value.ends_with('"') && value.len() >= 2)
            || (value.starts_with('\'') && value.ends_with('\'') && value.len() >= 2)
        {
            &value[1..value.len() - 1]
        } else {
            value
        };
        if value.is_empty() {
            continue;
        }
        match key {
            "client_name" => meta.client_name = Some(value.to_string()),
            "name" => meta.name = Some(value.to_string()),
            _ => {}
        }
    }
    meta
}

/// Read `workspace.yaml` next to `events.jsonl` (best-effort; absence ⇒ default).
fn read_workspace_metadata(events_path: &Path) -> WorkspaceMetadata {
    let Some(yaml_path) = workspace_metadata_path(events_path) else {
        return WorkspaceMetadata::default();
    };
    match std::fs::read_to_string(&yaml_path) {
        Ok(s) => parse_flat_yaml(&s),
        Err(_) => WorkspaceMetadata::default(),
    }
}

fn workspace_metadata_path(events_path: &Path) -> Option<PathBuf> {
    events_path.parent().map(|dir| dir.join("workspace.yaml"))
}

fn classify_client(meta: &WorkspaceMetadata) -> ClientKind {
    match meta.client_name.as_deref() {
        Some("github/autopilot") => ClientKind::Desktop,
        // "github/cli" or anything else (including missing) → CLI.
        _ => ClientKind::Cli,
    }
}

/// Group sessions by `cwd` to expose virtual `copilot-cli://<cwd>` projects.
pub fn scan_projects() -> Result<Vec<ClaudeProject>, String> {
    let base = match get_base_path() {
        Some(base) => base,
        None => return Ok(Vec::new()),
    };
    scan_projects_filtered(&base, None, ClientKind::Cli)
}

/// Group sessions by `cwd` to expose virtual `copilot-desktop://<cwd>` projects.
pub fn scan_desktop_projects() -> Result<Vec<ClaudeProject>, String> {
    let base = match get_base_path() {
        Some(base) => base,
        None => return Ok(Vec::new()),
    };
    scan_projects_filtered(&base, None, ClientKind::Desktop)
}

pub fn scan_projects_from_path(
    base_path: &str,
    custom_directory_label: Option<&str>,
) -> Result<Vec<ClaudeProject>, String> {
    scan_projects_filtered(base_path, custom_directory_label, ClientKind::Cli)
}

pub fn scan_desktop_projects_from_path(
    base_path: &str,
    custom_directory_label: Option<&str>,
) -> Result<Vec<ClaudeProject>, String> {
    scan_projects_filtered(base_path, custom_directory_label, ClientKind::Desktop)
}

#[allow(clippy::unnecessary_wraps)] // Result kept to match public API shape.
fn scan_projects_filtered(
    base_path: &str,
    custom_directory_label: Option<&str>,
    client: ClientKind,
) -> Result<Vec<ClaudeProject>, String> {
    let root = get_session_root_from_base(base_path);
    if !root.is_dir() {
        return Ok(Vec::new());
    }

    let entries: Vec<PathBuf> = WalkDir::new(&root)
        .follow_links(false)
        .min_depth(2)
        .max_depth(2)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter(|e| is_events_jsonl(e.path()))
        .map(walkdir::DirEntry::into_path)
        .collect();

    // Parse files in parallel; cache hits are essentially free, misses dominate
    // on first scan where there's a big multi-MB events.jsonl in the mix.
    let infos: Vec<SessionInfo> = entries
        .par_iter()
        .filter_map(|path| extract_session_info_cached(path).ok())
        .filter(|info| info.message_count > 0 && info.client_kind == client)
        .collect();

    let mut project_map: HashMap<String, Vec<SessionInfo>> = HashMap::new();
    for info in infos {
        let cwd = info.cwd.clone().unwrap_or_else(|| "unknown".to_string());
        project_map.entry(cwd).or_default().push(info);
    }

    let mut projects: Vec<ClaudeProject> = project_map
        .into_iter()
        .filter(|(_, sessions)| !sessions.is_empty())
        .map(|(cwd, sessions)| {
            let name = project_name_for_cwd(&cwd);
            let session_count = sessions.len();
            let message_count: usize = sessions.iter().map(|s| s.message_count).sum();
            let last_modified = sessions
                .iter()
                .map(|s| s.last_modified.as_str())
                .max()
                .unwrap_or("")
                .to_string();
            ClaudeProject {
                name,
                path: build_project_path(&cwd, custom_directory_label.map(|_| base_path), client),
                actual_path: cwd,
                session_count,
                message_count,
                last_modified,
                git_info: None,
                provider: Some(client.provider_id().to_string()),
                storage_type: None,
                custom_directory_label: custom_directory_label.map(ToString::to_string),
                entrypoint: None,
            }
        })
        .collect();

    projects.sort_by(|a, b| b.last_modified.cmp(&a.last_modified));
    Ok(projects)
}

/// Load every session whose recorded `cwd` matches `project_path`.
pub fn load_sessions(
    project_path: &str,
    _exclude_sidechain: bool,
) -> Result<Vec<ClaudeSession>, String> {
    let (base_path, target_cwd, client) = parse_project_path(project_path)?;
    let root = match base_path {
        Some(base_path) => {
            let base = Path::new(&base_path);
            if !is_wsl_unc_path(base) {
                return Err("Copilot CLI project path has an unsupported base path".to_string());
            }
            get_session_root_from_base(&base_path)
        }
        None => match get_session_root() {
            Ok(p) => p,
            Err(_) => return Ok(Vec::new()),
        },
    };
    if !root.is_dir() {
        return Ok(Vec::new());
    }

    let entries: Vec<PathBuf> = WalkDir::new(&root)
        .follow_links(false)
        .min_depth(2)
        .max_depth(2)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter(|e| is_events_jsonl(e.path()))
        .map(walkdir::DirEntry::into_path)
        .collect();

    // Parallel cached extraction. After the first scan most calls hit the
    // mtime cache and return instantly.
    let mut sessions: Vec<ClaudeSession> = entries
        .par_iter()
        .filter_map(|path| extract_session_info_cached(path).ok())
        .filter(|info| info.message_count > 0 && info.client_kind == client)
        .filter(|info| info.cwd.as_deref().unwrap_or("unknown") == target_cwd)
        .map(|info| ClaudeSession {
            session_id: info.file_path.clone(),
            actual_session_id: info.session_id,
            file_path: info.file_path,
            project_name: Path::new(&target_cwd)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            message_count: info.message_count,
            first_message_time: info.first_message_time,
            last_message_time: info.last_message_time,
            last_modified: info.last_modified,
            has_tool_use: info.has_tool_use,
            has_errors: false,
            summary: info.summary,
            is_renamed: false,
            provider: Some(client.provider_id().to_string()),
            storage_type: None,
            entrypoint: Some(info.client_kind.entrypoint().to_string()),
        })
        .collect();

    sessions.sort_by(|a, b| b.last_modified.cmp(&a.last_modified));
    Ok(sessions)
}

/// Stream messages out of `events.jsonl`.
#[allow(unsafe_code)] // Required for mmap performance optimization
pub fn load_messages(session_path: &str) -> Result<Vec<ClaudeMessage>, String> {
    let path = Path::new(session_path);
    if !path.exists() {
        return Err(format!("Session file not found: {session_path}"));
    }
    let canonical = validate_session_path(path, session_path)
        .or_else(|_| validate_wsl_session_path(path, session_path))?;

    let client = classify_client(&read_workspace_metadata(&canonical));

    let file = File::open(&canonical).map_err(|e| e.to_string())?;
    // SAFETY: file is opened read-only and we only read the mapping.
    let mmap = unsafe { Mmap::map(&file) }.map_err(|e| e.to_string())?;
    let ranges = find_line_ranges(&mmap);

    let mut messages: Vec<ClaudeMessage> = Vec::new();
    let mut session_id = String::new();
    let mut current_model: Option<String> = None;
    let mut counter: u64 = 0;

    for &(start, end) in &ranges {
        let mut buf = mmap[start..end].to_vec();
        let val: Value = match simd_json::from_slice(&mut buf) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let event_type = val.get("type").and_then(Value::as_str).unwrap_or("");
        let timestamp = val
            .get("timestamp")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let data = match val.get("data") {
            Some(d) => d,
            None => continue,
        };

        match event_type {
            "session.start" | "session.resume" => {
                if session_id.is_empty() {
                    if let Some(id) = data.get("sessionId").and_then(Value::as_str) {
                        session_id = id.to_string();
                    }
                }
                if let Some(model) = data.get("selectedModel").and_then(Value::as_str) {
                    current_model = Some(model.to_string());
                }
            }
            "session.model_change" => {
                if let Some(model) = data.get("newModel").and_then(Value::as_str) {
                    current_model = Some(model.to_string());
                }
            }
            "system.message" => {
                if let Some(msg) =
                    convert_system_message(data, &session_id, &timestamp, &mut counter, client)
                {
                    messages.push(msg);
                }
            }
            "user.message" => {
                if let Some(msg) = convert_user_message(
                    data,
                    val.get("id").and_then(Value::as_str),
                    &session_id,
                    &timestamp,
                    &mut counter,
                    client,
                ) {
                    messages.push(msg);
                }
            }
            "assistant.message" => {
                if let Some(msg) = convert_assistant_message(
                    data,
                    val.get("id").and_then(Value::as_str),
                    &session_id,
                    &timestamp,
                    current_model.as_deref(),
                    &mut counter,
                    client,
                ) {
                    messages.push(msg);
                }
            }
            "tool.execution_complete" => {
                if let Some((tool_use_id, block)) = build_tool_result_block(data) {
                    merge_tool_result_into_assistant(&mut messages, &tool_use_id, block);
                }
            }
            _ => {}
        }
    }

    Ok(messages)
}

/// Naive case-insensitive search across every events.jsonl.
pub fn search(query: &str, limit: usize) -> Result<Vec<ClaudeMessage>, String> {
    let base = match get_base_path() {
        Some(base) => base,
        None => return Ok(Vec::new()),
    };
    search_filtered(&base, None, query, limit, ClientKind::Cli)
}

/// Same as `search`, but only matches sessions whose workspace.yaml
/// classifies them as the Desktop client.
pub fn search_desktop(query: &str, limit: usize) -> Result<Vec<ClaudeMessage>, String> {
    let base = match get_base_path() {
        Some(base) => base,
        None => return Ok(Vec::new()),
    };
    search_filtered(&base, None, query, limit, ClientKind::Desktop)
}

/// WSL/custom-path search. Hits carry the base-qualified project path that
/// [`scan_projects_from_path`] emits when given a directory label, which the
/// WSL scan always passes.
pub fn search_from_path(
    base_path: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<ClaudeMessage>, String> {
    search_filtered(base_path, Some(base_path), query, limit, ClientKind::Cli)
}

/// Desktop counterpart of [`search_from_path`].
pub fn search_desktop_from_path(
    base_path: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<ClaudeMessage>, String> {
    search_filtered(
        base_path,
        Some(base_path),
        query,
        limit,
        ClientKind::Desktop,
    )
}

/// Search one client's sessions under `base_path`. Each hit carries the
/// sub-project `path` the scan builds for its session (`project_base` as in
/// [`build_project_path`]), so the unified Copilot search can map it onto the
/// merged project.
#[allow(clippy::unnecessary_wraps)] // Result kept to match public API shape.
fn search_filtered(
    base_path: &str,
    project_base: Option<&str>,
    query: &str,
    limit: usize,
    client: ClientKind,
) -> Result<Vec<ClaudeMessage>, String> {
    let root = get_session_root_from_base(base_path);
    if !root.is_dir() {
        return Ok(Vec::new());
    }

    let query_lower = query.to_lowercase();
    let mut results = Vec::new();

    for entry in WalkDir::new(&root)
        .follow_links(false)
        .min_depth(2)
        .max_depth(2)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter(|e| is_events_jsonl(e.path()))
    {
        // Cheap filter: skip whole session if it isn't the requested client.
        let session_client = classify_client(&read_workspace_metadata(entry.path()));
        if session_client != client {
            continue;
        }
        if let Ok(messages) = load_messages(&entry.path().to_string_lossy()) {
            // Resolved on the first hit only: same cached session info and
            // "unknown" fallback the scan groups by.
            let mut project: Option<(String, String)> = None;
            for mut msg in messages {
                if results.len() >= limit {
                    return Ok(results);
                }
                if let Some(content) = &msg.content {
                    if search_json_value_case_insensitive(content, &query_lower) {
                        let (name, path) = project.get_or_insert_with(|| {
                            let cwd = extract_session_info_cached(entry.path())
                                .ok()
                                .and_then(|info| info.cwd)
                                .unwrap_or_else(|| "unknown".to_string());
                            (
                                project_name_for_cwd(&cwd),
                                build_project_path(&cwd, project_base, client),
                            )
                        });
                        msg.project_name = Some(name.clone());
                        msg.project_path = Some(path.clone());
                        results.push(msg);
                    }
                }
            }
        }
    }

    Ok(results)
}

// ============================================================================
// Internal helpers
// ============================================================================

/// Process-wide cache of parsed session metadata, keyed by absolute events.jsonl
/// path with the event log and workspace.yaml mtimes as freshness markers. Both
/// `scan_projects` and `load_sessions` walk every session under
/// `~/.copilot/session-state/` (the CLI doesn't physically group sessions by
/// cwd), so without this cache we'd reparse the entire JSONL stream on every
/// project click and on every stats recalculation. Cache entries are
/// O(`num_sessions`); a single `SessionInfo` is ~200 bytes, so even 10k sessions
/// stays well under 5 MB.
static SESSION_INFO_CACHE: Lazy<Mutex<HashMap<PathBuf, (SessionInfoCacheFreshness, SessionInfo)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

/// Cached version of [`extract_session_info`]. Looks up `events_path` in the
/// process-wide cache; on miss or stale mtime, parses and stores. The lock is
/// held only for the lookup/insert, never across the parse, so concurrent
/// workers can parse different files in parallel.
fn extract_session_info_cached(events_path: &Path) -> Result<SessionInfo, String> {
    let freshness = session_info_cache_freshness(events_path);

    if let Some(freshness) = freshness {
        if let Some(cached) = SESSION_INFO_CACHE
            .lock()
            .ok()
            .and_then(|map| map.get(events_path).cloned())
        {
            if cached.0 == freshness {
                return Ok(cached.1);
            }
        }
    }

    let info = extract_session_info(events_path)?;
    if let Some(freshness) = freshness {
        if let Ok(mut map) = SESSION_INFO_CACHE.lock() {
            map.insert(events_path.to_path_buf(), (freshness, info.clone()));
        }
    }
    Ok(info)
}

fn session_info_cache_freshness(events_path: &Path) -> Option<SessionInfoCacheFreshness> {
    let events_mtime = std::fs::metadata(events_path)
        .and_then(|m| m.modified())
        .ok()?;
    let workspace_mtime = workspace_metadata_path(events_path)
        .and_then(|path| std::fs::metadata(path).and_then(|m| m.modified()).ok());
    Some(SessionInfoCacheFreshness {
        events_mtime,
        workspace_mtime,
    })
}

#[allow(unsafe_code)] // mmap is needed for performance over large event logs
fn extract_session_info(events_path: &Path) -> Result<SessionInfo, String> {
    let file = File::open(events_path).map_err(|e| e.to_string())?;
    // SAFETY: file is opened read-only and only read via the mapping.
    let mmap = unsafe { Mmap::map(&file) }.map_err(|e| e.to_string())?;
    let ranges = find_line_ranges(&mmap);

    let mut session_id = String::new();
    let mut cwd: Option<String> = None;
    let mut message_count = 0usize;
    let mut first_time = String::new();
    let mut last_time = String::new();
    let mut has_tool_use = false;
    let mut summary: Option<String> = None;

    for &(start, end) in &ranges {
        let mut buf = mmap[start..end].to_vec();
        let val: Value = match simd_json::from_slice(&mut buf) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let event_type = val.get("type").and_then(Value::as_str).unwrap_or("");
        let ts = val
            .get("timestamp")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let data = val.get("data");

        match event_type {
            "session.start" | "session.resume" => {
                if let Some(d) = data {
                    if session_id.is_empty() {
                        if let Some(id) = d.get("sessionId").and_then(Value::as_str) {
                            session_id = id.to_string();
                        }
                    }
                    if cwd.is_none() {
                        cwd = d
                            .get("context")
                            .and_then(|c| c.get("cwd"))
                            .and_then(Value::as_str)
                            .map(String::from);
                    }
                }
            }
            "user.message" | "assistant.message" | "system.message" => {
                if !is_renderable_message_event(event_type, data) {
                    continue;
                }

                message_count += 1;
                if first_time.is_empty() && !ts.is_empty() {
                    first_time.clone_from(&ts);
                }
                if !ts.is_empty() {
                    last_time.clone_from(&ts);
                }
                if summary.is_none() && event_type == "user.message" {
                    if let Some(text) = data.and_then(|d| d.get("content")).and_then(Value::as_str)
                    {
                        let preview = truncate_preview(text, 200);
                        if !preview.is_empty() {
                            summary = Some(preview);
                        }
                    }
                }
            }
            "tool.execution_start" | "tool.execution_complete" => {
                has_tool_use = true;
            }
            // "assistant.turn_start" / "assistant.turn_end" and other unknown
            // event types are intentionally skipped.
            _ => {}
        }
    }

    let last_modified = if last_time.is_empty() {
        std::fs::metadata(events_path)
            .ok()
            .and_then(|m| m.modified().ok())
            .map(|t| {
                let dt: DateTime<Utc> = t.into();
                dt.to_rfc3339()
            })
            .unwrap_or_else(|| Utc::now().to_rfc3339())
    } else {
        last_time.clone()
    };

    let workspace = read_workspace_metadata(events_path);
    let client_kind = classify_client(&workspace);

    // Prefer workspace.yaml's user-friendly `name` as the session summary
    // when present; the Desktop app sets it from the first user prompt and
    // the CLI sometimes sets it via `/name`.
    let summary = workspace
        .name
        .filter(|s| !s.is_empty())
        .map(|s| truncate_preview(&s, 200))
        .or(summary);

    Ok(SessionInfo {
        session_id,
        cwd,
        message_count,
        first_message_time: first_time,
        last_message_time: last_time,
        last_modified,
        file_path: events_path.to_string_lossy().to_string(),
        has_tool_use,
        summary,
        client_kind,
    })
}

fn truncate_preview(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((idx, _)) => format!("{}...", &text[..idx]),
        None => text.to_string(),
    }
}

fn is_renderable_message_event(event_type: &str, data: Option<&Value>) -> bool {
    let Some(data) = data else {
        return false;
    };

    match event_type {
        "system.message" | "user.message" => data
            .get("content")
            .and_then(Value::as_str)
            .map(|content| !content.is_empty())
            .unwrap_or(false),
        "assistant.message" => {
            data.get("content")
                .and_then(Value::as_str)
                .map(|content| !content.is_empty())
                .unwrap_or(false)
                || data
                    .get("toolRequests")
                    .and_then(Value::as_array)
                    .map(|requests| !requests.is_empty())
                    .unwrap_or(false)
                || reasoning_text(data).is_some()
        }
        _ => false,
    }
}

/// Reasoning text of an `assistant.message`, unless blank.
fn reasoning_text(data: &Value) -> Option<&str> {
    data.get("reasoningText")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}

fn convert_system_message(
    data: &Value,
    session_id: &str,
    timestamp: &str,
    counter: &mut u64,
    client: ClientKind,
) -> Option<ClaudeMessage> {
    let content = data.get("content").and_then(Value::as_str)?;
    if content.is_empty() {
        return None;
    }
    *counter += 1;
    let body = serde_json::json!([{ "type": "text", "text": content }]);
    let mut msg = build_provider_message(
        client.provider_id(),
        format!("copilot-cli-system-{counter}"),
        session_id,
        timestamp.to_string(),
        "system",
        Some("system"),
        Some(body),
        None,
    );
    msg.subtype = Some("system_prompt".to_string());
    msg.level = Some("info".to_string());
    Some(msg)
}

fn convert_user_message(
    data: &Value,
    event_id: Option<&str>,
    session_id: &str,
    timestamp: &str,
    counter: &mut u64,
    client: ClientKind,
) -> Option<ClaudeMessage> {
    let content = data.get("content").and_then(Value::as_str)?;
    if content.is_empty() {
        return None;
    }
    *counter += 1;
    let body = serde_json::json!([{ "type": "text", "text": content }]);
    let uuid = event_id
        .map(str::to_string)
        .unwrap_or_else(|| format!("copilot-cli-user-{counter}"));
    Some(build_provider_message(
        client.provider_id(),
        uuid,
        session_id,
        timestamp.to_string(),
        "user",
        Some("user"),
        Some(body),
        None,
    ))
}

fn convert_assistant_message(
    data: &Value,
    event_id: Option<&str>,
    session_id: &str,
    timestamp: &str,
    model: Option<&str>,
    counter: &mut u64,
    client: ClientKind,
) -> Option<ClaudeMessage> {
    *counter += 1;
    let uuid = event_id
        .map(str::to_string)
        .unwrap_or_else(|| format!("copilot-cli-assistant-{counter}"));

    let mut blocks: Vec<Value> = Vec::new();

    if let Some(reasoning) = reasoning_text(data) {
        blocks.push(serde_json::json!({ "type": "thinking", "thinking": reasoning }));
    }

    if let Some(text) = data.get("content").and_then(Value::as_str) {
        if !text.is_empty() {
            blocks.push(serde_json::json!({ "type": "text", "text": text }));
        }
    }

    if let Some(requests) = data.get("toolRequests").and_then(Value::as_array) {
        for req in requests {
            let id = req
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let name = req
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_string();
            let input = tool_arguments(&name, req.get("arguments"));
            blocks.push(serde_json::json!({
                "type": "tool_use",
                "id": id,
                "name": name,
                "input": input,
            }));
        }
    }

    if blocks.is_empty() {
        return None;
    }

    let output_tokens = data
        .get("outputTokens")
        .and_then(Value::as_u64)
        .map(|n| n as u32);
    let usage = output_tokens.map(|out| TokenUsage {
        input_tokens: None,
        output_tokens: Some(out),
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
        reasoning_tokens: None,
        service_tier: None,
        ..Default::default()
    });

    let message_id = data
        .get("messageId")
        .and_then(Value::as_str)
        .map(String::from);

    let tool_use = blocks
        .iter()
        .find(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))
        .cloned();

    let mut msg = build_provider_message(
        client.provider_id(),
        uuid,
        session_id,
        timestamp.to_string(),
        "assistant",
        Some("assistant"),
        Some(Value::Array(blocks)),
        model.map(String::from),
    );
    msg.tool_use = tool_use;
    msg.usage = usage;
    msg.message_id = message_id;
    Some(msg)
}

/// Arguments of a tool request as an object. A `"custom"` (grammar-based)
/// tool such as `apply_patch` sends its input as a string; like the Codex
/// provider, a patch becomes `{"patch": …}` and other text that is not a
/// JSON object `{"input": …}`.
fn tool_arguments(name: &str, arguments: Option<&Value>) -> Value {
    match arguments {
        None | Some(Value::Null) => Value::Object(serde_json::Map::default()),
        Some(Value::String(text)) => match serde_json::from_str::<Value>(text) {
            Ok(parsed @ Value::Object(_)) => parsed,
            _ if name == "apply_patch" => serde_json::json!({ "patch": text }),
            _ => serde_json::json!({ "input": text }),
        },
        Some(other) => other.clone(),
    }
}

/// A `tool.execution_complete` event as a `tool_result` block. The text is
/// `result.detailedContent`, which Copilot keeps for display (an edit's
/// diff), else the model-facing `result.content`, else the 1.0.45-era
/// `result.text_result_for_llm`; a call without a result shows
/// `error.message`. A `content` or `error` of another shape is kept as it is.
/// The call failed when `success` is false or the shell exited non-zero
/// (`shellExecution.exitCode`), which Copilot records as a success.
fn build_tool_result_block(data: &Value) -> Option<(String, Value)> {
    let tool_use_id = data
        .get("toolCallId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?
        .to_string();
    let exit_code = data
        .get("shellExecution")
        .and_then(|shell| shell.get("exitCode"))
        .and_then(Value::as_i64);
    let success =
        data.get("success").and_then(Value::as_bool).unwrap_or(true) && exit_code.unwrap_or(0) == 0;
    let result = data.get("result");
    let error = data.get("error");
    let result_text = |key: &str| {
        result
            .and_then(|r| r.get(key))
            .filter(|value| value.as_str().is_some_and(|text| !text.is_empty()))
    };
    let content = result_text("detailedContent")
        .or_else(|| result_text("content"))
        .or_else(|| result_text("text_result_for_llm"))
        .or_else(|| {
            result
                .and_then(|r| r.get("content"))
                .filter(|value| !value.is_null() && !value.is_string())
        })
        .or_else(|| {
            error
                .and_then(|e| e.get("message"))
                .filter(|message| message.is_string())
        })
        .or_else(|| error.filter(|e| !e.is_null()))
        .cloned()
        .unwrap_or(Value::String(String::new()));

    let mut block = serde_json::json!({
        "type": "tool_result",
        "tool_use_id": tool_use_id,
        "content": content,
    });
    if !success {
        if let Some(obj) = block.as_object_mut() {
            obj.insert("is_error".to_string(), Value::Bool(true));
        }
    }
    Some((tool_use_id, block))
}

fn merge_tool_result_into_assistant(
    messages: &mut [ClaudeMessage],
    tool_use_id: &str,
    block: Value,
) {
    for prev in messages.iter_mut().rev() {
        if prev.message_type != "assistant" {
            continue;
        }
        let matches = prev
            .content
            .as_ref()
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter().any(|item| {
                    item.get("type").and_then(Value::as_str) == Some("tool_use")
                        && item.get("id").and_then(Value::as_str) == Some(tool_use_id)
                })
            })
            .unwrap_or(false);
        if matches {
            if let Some(Value::Array(arr)) = prev.content.as_mut() {
                arr.push(block);
            }
            return;
        }
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use serial_test::serial;
    use std::ffi::OsString;
    use std::fs;
    use tempfile::TempDir;

    struct EnvVarGuard {
        key: &'static str,
        original: Option<OsString>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: &std::path::Path) -> Self {
            let original = std::env::var_os(key);
            std::env::set_var(key, value);
            Self { key, original }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            if let Some(value) = self.original.as_ref() {
                std::env::set_var(self.key, value);
            } else {
                std::env::remove_var(self.key);
            }
        }
    }

    fn write_events(dir: &Path, lines: &[Value]) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join("events.jsonl");
        let body = lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&path, body).unwrap();
        path
    }

    fn write_session(root: &Path, session_id: &str, lines: &[Value]) -> PathBuf {
        let session_dir = root.join("session-state").join(session_id);
        write_events(&session_dir, lines)
    }

    #[test]
    #[serial]
    fn detect_uses_copilot_cli_home_env() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("session-state")).unwrap();
        let _home_guard = EnvVarGuard::set("HOME", tmp.path());
        let _env_guard = EnvVarGuard::set("COPILOT_CLI_HOME", tmp.path());

        let info = detect().expect("provider detected");
        assert_eq!(info.id, "copilot");
        assert!(info.is_available);
        assert_eq!(info.base_path, tmp.path().to_string_lossy());
    }

    /// `COPILOT_HOME` is the variable Copilot reads; `COPILOT_CLI_HOME` only
    /// counts when it names no directory.
    #[test]
    #[serial]
    fn copilot_home_wins_over_copilot_cli_home() {
        let official = TempDir::new().unwrap();
        let fallback = TempDir::new().unwrap();
        let _fallback_guard = EnvVarGuard::set("COPILOT_CLI_HOME", fallback.path());

        {
            let _official_guard = EnvVarGuard::set("COPILOT_HOME", official.path());
            assert_eq!(
                get_base_path().as_deref(),
                Some(&*official.path().to_string_lossy())
            );
        }

        let _official_guard = EnvVarGuard::set("COPILOT_HOME", &official.path().join("missing"));
        assert_eq!(
            get_base_path().as_deref(),
            Some(&*fallback.path().to_string_lossy())
        );
    }

    #[test]
    #[serial]
    fn scan_groups_sessions_by_cwd() {
        let tmp = TempDir::new().unwrap();
        let _env_guard = EnvVarGuard::set("COPILOT_CLI_HOME", tmp.path());

        write_session(
            tmp.path(),
            "11111111-1111-1111-1111-111111111111",
            &[
                json!({
                    "type": "session.start",
                    "data": {
                        "sessionId": "11111111-1111-1111-1111-111111111111",
                        "context": {"cwd": "/repo/a"}
                    },
                    "timestamp": "2026-01-01T00:00:00.000Z"
                }),
                json!({
                    "type": "user.message",
                    "data": {"content": "hello"},
                    "timestamp": "2026-01-01T00:00:01.000Z"
                }),
            ],
        );
        write_session(
            tmp.path(),
            "22222222-2222-2222-2222-222222222222",
            &[
                json!({
                    "type": "session.start",
                    "data": {
                        "sessionId": "22222222-2222-2222-2222-222222222222",
                        "context": {"cwd": "/repo/a"}
                    },
                    "timestamp": "2026-01-02T00:00:00.000Z"
                }),
                json!({
                    "type": "user.message",
                    "data": {"content": "second"},
                    "timestamp": "2026-01-02T00:00:01.000Z"
                }),
            ],
        );
        write_session(
            tmp.path(),
            "33333333-3333-3333-3333-333333333333",
            &[
                json!({
                    "type": "session.start",
                    "data": {
                        "sessionId": "33333333-3333-3333-3333-333333333333",
                        "context": {"cwd": "/repo/b"}
                    },
                    "timestamp": "2026-01-03T00:00:00.000Z"
                }),
                json!({
                    "type": "user.message",
                    "data": {"content": "third"},
                    "timestamp": "2026-01-03T00:00:01.000Z"
                }),
            ],
        );

        let projects = scan_projects().unwrap();
        assert_eq!(projects.len(), 2);
        let project_a = projects
            .iter()
            .find(|p| p.actual_path == "/repo/a")
            .expect("project /repo/a present");
        assert_eq!(project_a.session_count, 2);
        assert!(project_a.path.starts_with("copilot-cli://"));
        assert_eq!(project_a.provider.as_deref(), Some("copilot"));
    }

    #[test]
    #[serial]
    fn search_hits_carry_scanned_project_path_for_same_named_cwds() {
        let tmp = TempDir::new().unwrap();
        let _env_guard = EnvVarGuard::set("COPILOT_CLI_HOME", tmp.path());
        for (id, cwd) in [("sa", "/work/client-a/app"), ("sb", "/work/client-b/app")] {
            write_session(
                tmp.path(),
                id,
                &[
                    json!({
                        "type": "session.start",
                        "data": {"sessionId": id, "context": {"cwd": cwd}},
                        "timestamp": "2026-01-01T00:00:00.000Z"
                    }),
                    json!({
                        "type": "user.message",
                        "data": {"content": format!("needle {id}")},
                        "timestamp": "2026-01-01T00:00:01.000Z"
                    }),
                ],
            );
        }
        let base = tmp.path().to_string_lossy().to_string();

        // Native form, then the base-qualified WSL form.
        for (projects, hits) in [
            (scan_projects().unwrap(), search("needle", 10).unwrap()),
            (
                scan_projects_from_path(&base, Some("WSL")).unwrap(),
                search_from_path(&base, "needle", 10).unwrap(),
            ),
        ] {
            let path_of = |cwd: &str| {
                projects
                    .iter()
                    .find(|p| p.actual_path == cwd)
                    .map(|p| p.path.clone())
                    .unwrap()
            };
            let a = path_of("/work/client-a/app");
            let b = path_of("/work/client-b/app");
            assert_ne!(a, b);
            assert_eq!(hits.len(), 2);
            for hit in &hits {
                let expected = if hit.session_id == "sa" { &a } else { &b };
                assert_eq!(hit.project_path.as_ref(), Some(expected));
                assert_eq!(hit.project_name.as_deref(), Some("app"));
            }
        }
    }

    #[test]
    #[serial]
    fn scan_and_load_skip_empty_sessions() {
        let tmp = TempDir::new().unwrap();
        let _env_guard = EnvVarGuard::set("COPILOT_CLI_HOME", tmp.path());

        // session with no renderable messages; Copilot CLI often writes
        // startup-only logs that would otherwise spam the session list.
        write_session(
            tmp.path(),
            "44444444-4444-4444-4444-444444444444",
            &[
                json!({
                    "type": "session.start",
                    "data": {
                        "sessionId": "44444444-4444-4444-4444-444444444444",
                        "context": {"cwd": "/repo/empty"}
                    },
                    "timestamp": "2026-01-04T00:00:00.000Z"
                }),
                json!({
                    "type": "system.message",
                    "data": {"content": ""},
                    "timestamp": "2026-01-04T00:00:01.000Z"
                }),
            ],
        );
        // session with at least one user message
        write_session(
            tmp.path(),
            "55555555-5555-5555-5555-555555555555",
            &[
                json!({
                    "type": "session.start",
                    "data": {
                        "sessionId": "55555555-5555-5555-5555-555555555555",
                        "context": {"cwd": "/repo/used"}
                    },
                    "timestamp": "2026-01-05T00:00:00.000Z"
                }),
                json!({
                    "type": "user.message",
                    "data": {"content": "hi"},
                    "timestamp": "2026-01-05T00:00:01.000Z"
                }),
            ],
        );

        let projects = scan_projects().unwrap();
        let paths: Vec<_> = projects.iter().map(|p| p.actual_path.as_str()).collect();
        assert!(
            paths.contains(&"/repo/used"),
            "non-empty session's project must be listed: {paths:?}",
        );
        assert!(
            !paths.contains(&"/repo/empty"),
            "empty-session-only project must be skipped: {paths:?}",
        );

        let sessions = load_sessions("copilot-cli:///repo/empty", false).unwrap();
        assert!(
            sessions.is_empty(),
            "empty sessions must not surface in load_sessions: {sessions:?}",
        );
    }

    #[test]
    #[serial]
    fn load_messages_pairs_tool_use_and_result() {
        let tmp = TempDir::new().unwrap();
        let _env_guard = EnvVarGuard::set("COPILOT_CLI_HOME", tmp.path());

        let session_path = write_session(
            tmp.path(),
            "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            &[
                json!({
                    "type": "session.start",
                    "data": {
                        "sessionId": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                        "context": {"cwd": "/repo"}
                    },
                    "timestamp": "2026-01-01T00:00:00.000Z"
                }),
                json!({
                    "type": "user.message",
                    "data": {"content": "ls"},
                    "timestamp": "2026-01-01T00:00:01.000Z"
                }),
                json!({
                    "type": "assistant.message",
                    "data": {
                        "messageId": "asst-1",
                        "content": "running ls",
                        "toolRequests": [{
                            "toolCallId": "tool-1",
                            "name": "bash",
                            "arguments": {"command": "ls"}
                        }],
                        "outputTokens": 42
                    },
                    "timestamp": "2026-01-01T00:00:02.000Z"
                }),
                json!({
                    "type": "tool.execution_complete",
                    "data": {
                        "toolCallId": "tool-1",
                        "success": true,
                        "result": {"content": "file1\nfile2"}
                    },
                    "timestamp": "2026-01-01T00:00:03.000Z"
                }),
            ],
        );

        let messages = load_messages(&session_path.to_string_lossy()).unwrap();
        assert_eq!(messages.len(), 2, "expected user + merged assistant");
        let assistant = &messages[1];
        assert_eq!(assistant.message_type, "assistant");
        let blocks = assistant.content.as_ref().unwrap().as_array().unwrap();
        let kinds: Vec<&str> = blocks
            .iter()
            .map(|b| b.get("type").and_then(Value::as_str).unwrap_or(""))
            .collect();
        assert_eq!(kinds, vec!["text", "tool_use", "tool_result"]);
        let tool_result = blocks.last().unwrap();
        assert_eq!(
            tool_result.get("tool_use_id").and_then(Value::as_str),
            Some("tool-1")
        );
        assert_eq!(
            assistant
                .usage
                .as_ref()
                .and_then(|u| u.output_tokens)
                .unwrap(),
            42
        );
        assert_eq!(assistant.message_id.as_deref(), Some("asst-1"));
    }

    /// Events as Copilot CLI 1.0.116 writes them, trimmed to the fields the
    /// reader uses.
    fn tool_session(root: &Path) -> PathBuf {
        write_session(
            root,
            "cccccccc-cccc-cccc-cccc-cccccccccccc",
            &[
                json!({"type": "session.start", "timestamp": "2026-11-26T09:00:00.000Z",
                    "data": {"sessionId": "cccccccc-cccc-cccc-cccc-cccccccccccc", "selectedModel": "gpt-4o", "context": {"cwd": "/repo"}}}),
                json!({"type": "user.message", "timestamp": "2026-11-26T09:00:01.000Z",
                    "data": {"content": "run the steps"}}),
                json!({"type": "assistant.message", "timestamp": "2026-11-26T09:00:02.000Z",
                "data": {"messageId": "m1", "content": "", "reasoningText": "Plan: run it.", "toolRequests": [
                    {"toolCallId": "c1", "name": "bash", "arguments": {"command": "exit 3"}, "type": "function"},
                    {"toolCallId": "c2", "name": "view", "arguments": {"path": "/nope"}, "type": "function"},
                    {"toolCallId": "c3", "name": "edit", "arguments": {"path": "a.md"}, "type": "function"},
                    {"toolCallId": "c4", "name": "apply_patch", "arguments": "*** Begin Patch", "type": "custom"},
                    {"toolCallId": "c5", "name": "bash", "arguments": "{\"command\":\"ls\"}", "type": "function"},
                    {"toolCallId": "c6", "name": "grep", "arguments": "needle", "type": "custom"},
                    {"toolCallId": "c7", "name": "list", "arguments": null, "type": "function"}
                ]}}),
                json!({"type": "tool.execution_complete", "timestamp": "2026-11-26T09:00:03.000Z",
                    "data": {"toolCallId": "c1", "success": true, "shellExecution": {"exitCode": 3},
                        "result": {"content": "boom\n<shellId: 1 completed with exit code 3>"}}}),
                json!({"type": "tool.execution_complete", "timestamp": "2026-11-26T09:00:03.100Z",
                    "data": {"toolCallId": "c2", "success": false, "result": null,
                        "error": {"message": "Permission denied because no interactive user response was available.", "code": "denied"}}}),
                json!({"type": "tool.execution_complete", "timestamp": "2026-11-26T09:00:03.200Z",
                    "data": {"toolCallId": "c3", "success": true,
                        "result": {"content": "File a.md updated with changes.", "detailedContent": "\ndiff --git a/a.md b/a.md\n-two\n+2"}}}),
                json!({"type": "tool.execution_complete", "timestamp": "2026-11-26T09:00:03.300Z",
                    "data": {"toolCallId": "c4", "success": true, "shellExecution": {"exitCode": 0},
                        "result": {"text_result_for_llm": "patched"}}}),
                // Shapes without a text or an error message are kept as they are.
                json!({"type": "tool.execution_complete", "timestamp": "2026-11-26T09:00:03.400Z",
                    "data": {"toolCallId": "c5", "success": true,
                        "result": {"content": [{"type": "text", "text": "a.rs"}]}}}),
                json!({"type": "tool.execution_complete", "timestamp": "2026-11-26T09:00:03.500Z",
                    "data": {"toolCallId": "c6", "success": false, "error": "no such tool"}}),
                json!({"type": "assistant.message", "timestamp": "2026-11-26T09:00:08.000Z",
                    "data": {"messageId": "m2", "content": "", "reasoningText": "Reviewing the diff.", "outputTokens": 12}}),
                json!({"type": "assistant.message", "timestamp": "2026-11-26T09:00:09.000Z",
                    "data": {"messageId": "m3", "content": "", "reasoningText": "  "}}),
            ],
        )
    }

    #[test]
    #[serial]
    fn reasoning_is_shown_and_a_reasoning_only_reply_counts() {
        let tmp = TempDir::new().unwrap();
        let _env_guard = EnvVarGuard::set("COPILOT_HOME", tmp.path());
        let _fallback_guard = EnvVarGuard::set("COPILOT_CLI_HOME", tmp.path());
        let path = tool_session(tmp.path());

        let messages = load_messages(&path.to_string_lossy()).unwrap();
        // The prompt, the tool-calling reply and the reasoning-only reply;
        // blank reasoning is no message.
        assert_eq!(messages.len(), 3);
        assert_eq!(
            messages[1].content.as_ref().unwrap()[0],
            json!({"type": "thinking", "thinking": "Plan: run it."})
        );
        assert_eq!(
            messages[2].content,
            Some(json!([{"type": "thinking", "thinking": "Reviewing the diff."}]))
        );
        assert_eq!(messages[2].model.as_deref(), Some("gpt-4o"));
        assert_eq!(
            messages[2].usage.as_ref().and_then(|u| u.output_tokens),
            Some(12)
        );
        // The list counts what is shown.
        assert_eq!(extract_session_info(&path).unwrap().message_count, 3);
    }

    #[test]
    #[serial]
    fn tool_calls_show_arguments_full_text_errors_and_exit_codes() {
        let tmp = TempDir::new().unwrap();
        let _env_guard = EnvVarGuard::set("COPILOT_HOME", tmp.path());
        let _fallback_guard = EnvVarGuard::set("COPILOT_CLI_HOME", tmp.path());
        let path = tool_session(tmp.path());

        let messages = load_messages(&path.to_string_lossy()).unwrap();
        let blocks = messages[1].content.as_ref().unwrap().as_array().unwrap();
        let input_of = |id: &str| {
            blocks
                .iter()
                .find(|b| b["type"] == "tool_use" && b["id"] == id)
                .unwrap()["input"]
                .clone()
        };
        // Content and `is_error`, which is set on failures only.
        let result_of = |id: &str| {
            let block = blocks
                .iter()
                .find(|b| b["type"] == "tool_result" && b["tool_use_id"] == id)
                .unwrap();
            (block["content"].clone(), block.get("is_error").cloned())
        };
        let failed = Some(json!(true));

        assert_eq!(input_of("c1"), json!({"command": "exit 3"}));
        assert_eq!(input_of("c4"), json!({"patch": "*** Begin Patch"}));
        assert_eq!(input_of("c5"), json!({"command": "ls"}));
        assert_eq!(input_of("c6"), json!({"input": "needle"}));
        assert_eq!(input_of("c7"), json!({}));

        // A shell that exited 3 is a failure though Copilot records success.
        assert_eq!(
            result_of("c1"),
            (
                json!("boom\n<shellId: 1 completed with exit code 3>"),
                failed.clone()
            )
        );
        assert_eq!(
            result_of("c2"),
            (
                json!("Permission denied because no interactive user response was available."),
                failed.clone()
            )
        );
        assert_eq!(
            result_of("c3"),
            (json!("\ndiff --git a/a.md b/a.md\n-two\n+2"), None)
        );
        assert_eq!(result_of("c4"), (json!("patched"), None));
        assert_eq!(
            result_of("c5"),
            (json!([{"type": "text", "text": "a.rs"}]), None)
        );
        assert_eq!(result_of("c6"), (json!("no such tool"), failed));
    }

    #[test]
    #[serial]
    fn load_messages_skips_malformed_lines() {
        let tmp = TempDir::new().unwrap();
        let _env_guard = EnvVarGuard::set("COPILOT_CLI_HOME", tmp.path());

        let session_dir = tmp
            .path()
            .join("session-state")
            .join("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb");
        fs::create_dir_all(&session_dir).unwrap();
        let path = session_dir.join("events.jsonl");
        let body = format!(
            "{}\n{}\n{}",
            json!({
                "type": "session.start",
                "data": {"sessionId": "x", "context": {"cwd": "/repo"}},
                "timestamp": "2026-01-01T00:00:00.000Z"
            }),
            "not json at all",
            json!({
                "type": "user.message",
                "data": {"content": "hi"},
                "timestamp": "2026-01-01T00:00:01.000Z"
            })
        );
        fs::write(&path, body).unwrap();

        let messages = load_messages(&path.to_string_lossy()).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].message_type, "user");
    }

    #[test]
    #[serial]
    fn load_messages_rejects_path_outside_root() {
        let tmp = TempDir::new().unwrap();
        let _env_guard = EnvVarGuard::set("COPILOT_CLI_HOME", tmp.path());
        fs::create_dir_all(tmp.path().join("session-state")).unwrap();

        let outside = TempDir::new().unwrap();
        let outside_file = outside.path().join("events.jsonl");
        fs::write(&outside_file, "{}").unwrap();
        let err =
            load_messages(&outside_file.to_string_lossy()).expect_err("path should be rejected");
        assert!(err.contains("outside Copilot CLI"));
    }

    #[test]
    fn project_name_for_path_handles_local_and_wsl_forms() {
        // Local form: basename of cwd
        assert_eq!(
            project_name_for_path("copilot-cli:///Users/jack/repos/my-app"),
            Some("my-app".to_string())
        );

        // WSL form: JSON-encoded { basePath, cwd }; must NOT return the JSON blob
        let wsl = build_project_path(
            "/home/jack/repos/my-app",
            Some(r"\\wsl$\Ubuntu\home\jack\.copilot"),
            ClientKind::Cli,
        );
        assert_eq!(project_name_for_path(&wsl), Some("my-app".to_string()));

        // Root cwd has no basename; falls back to the cwd string itself
        assert_eq!(
            project_name_for_path("copilot-cli:///"),
            Some("/".to_string())
        );
        // Empty cwd yields None
        assert_eq!(project_name_for_path("copilot-cli://"), None);

        // Desktop scheme uses the same logic.
        assert_eq!(
            project_name_for_path("copilot-desktop:///Users/jack/repos/my-app"),
            Some("my-app".to_string())
        );
    }

    #[test]
    fn parse_flat_yaml_handles_quotes_and_colons_in_values() {
        let text = "client_name: github/autopilot\nname: \"Hello: world\"\nbroken-line-no-colon\n";
        let meta = parse_flat_yaml(text);
        assert_eq!(meta.client_name.as_deref(), Some("github/autopilot"));
        assert_eq!(meta.name.as_deref(), Some("Hello: world"));

        // Single-quoted name
        let meta2 = parse_flat_yaml("name: 'Quoted Name'\n");
        assert_eq!(meta2.name.as_deref(), Some("Quoted Name"));

        // Empty value drops the key.
        let meta3 = parse_flat_yaml("name:\nclient_name: github/cli\n");
        assert!(meta3.name.is_none());
        assert_eq!(meta3.client_name.as_deref(), Some("github/cli"));

        // Comments and blank lines ignored.
        let meta4 = parse_flat_yaml("# comment\n\nclient_name: github/autopilot\n");
        assert_eq!(meta4.client_name.as_deref(), Some("github/autopilot"));
    }

    #[test]
    fn classify_client_routes_by_client_name() {
        let meta = WorkspaceMetadata {
            client_name: Some("github/autopilot".to_string()),
            name: None,
        };
        assert_eq!(classify_client(&meta), ClientKind::Desktop);

        let meta = WorkspaceMetadata {
            client_name: Some("github/cli".to_string()),
            name: None,
        };
        assert_eq!(classify_client(&meta), ClientKind::Cli);

        // Unknown / missing values default to Cli for back-compat with legacy
        // sessions that pre-date workspace.yaml.
        assert_eq!(
            classify_client(&WorkspaceMetadata::default()),
            ClientKind::Cli
        );

        let meta = WorkspaceMetadata {
            client_name: Some("github/something-new".to_string()),
            name: None,
        };
        assert_eq!(classify_client(&meta), ClientKind::Cli);
    }

    #[test]
    fn extract_session_info_picks_up_workspace_yaml_summary() {
        use std::fs;
        use tempfile::tempdir;

        let dir = tempdir().unwrap();
        let session_dir = dir.path().join("aaaa-bbbb");
        fs::create_dir(&session_dir).unwrap();

        let events = session_dir.join("events.jsonl");
        let payload = serde_json::json!({
            "type": "session.start",
            "timestamp": "2025-01-01T00:00:00Z",
            "data": { "sessionId": "s1", "context": { "cwd": "/tmp/proj" } }
        });
        let user = serde_json::json!({
            "type": "user.message",
            "timestamp": "2025-01-01T00:00:01Z",
            "data": { "content": "hi" }
        });
        fs::write(&events, format!("{payload}\n{user}\n")).unwrap();
        fs::write(
            session_dir.join("workspace.yaml"),
            "client_name: github/autopilot\nname: Friendly Session Name\n",
        )
        .unwrap();

        let info = extract_session_info(&events).unwrap();
        assert_eq!(info.client_kind, ClientKind::Desktop);
        assert_eq!(info.summary.as_deref(), Some("Friendly Session Name"));
    }

    #[test]
    fn cached_session_info_invalidates_when_workspace_yaml_appears() {
        use std::fs;
        use tempfile::tempdir;

        let dir = tempdir().unwrap();
        let session_dir = dir.path().join("cache-refresh");
        fs::create_dir(&session_dir).unwrap();

        let events = session_dir.join("events.jsonl");
        let payload = serde_json::json!({
            "type": "session.start",
            "timestamp": "2025-01-01T00:00:00Z",
            "data": { "sessionId": "s1", "context": { "cwd": "/tmp/proj" } }
        });
        let user = serde_json::json!({
            "type": "user.message",
            "timestamp": "2025-01-01T00:00:01Z",
            "data": { "content": "hi" }
        });
        fs::write(&events, format!("{payload}\n{user}\n")).unwrap();

        let before = extract_session_info_cached(&events).unwrap();
        assert_eq!(before.client_kind, ClientKind::Cli);
        assert_eq!(before.summary.as_deref(), Some("hi"));

        fs::write(
            session_dir.join("workspace.yaml"),
            "client_name: github/autopilot\nname: Delayed Workspace Name\n",
        )
        .unwrap();

        let after = extract_session_info_cached(&events).unwrap();
        assert_eq!(after.client_kind, ClientKind::Desktop);
        assert_eq!(after.summary.as_deref(), Some("Delayed Workspace Name"));
    }
}

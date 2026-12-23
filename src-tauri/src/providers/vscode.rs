//! VS Code Copilot Chat history provider.
//!
//! VS Code stores Copilot Chat conversations per workspace, under
//! `<UserData>/workspaceStorage/<hash>/chatSessions/<sessionUuid>.jsonl`.
//! Each `.jsonl` file is *not* a stream of messages — it's an append-only
//! patch log on top of an initial snapshot (`objectMutationLog.ts`):
//!
//! * line 1, `kind: 0`: full session snapshot
//!   (`requests[]`, `sessionId`, `creationDate`, `inputState`, …)
//! * `kind: 1`: set value at `k: ["a", "b", 2, …]` to `v`
//! * `kind: 2`: truncate the array at `k` to `i` when given, then append
//!   every item of `v` when given
//! * `kind: 3`: unset the value at `k` (an array keeps the slot)
//!
//! We replay the log into an in-memory `serde_json::Value` to recover the
//! final session state, then iterate `requests[]` to emit user/assistant
//! `ClaudeMessage`s. The workspace ↔ folder mapping comes from
//! `workspace.json`'s `folder` URI (same convention Cursor uses), so
//! sessions are grouped per real project directory.

use crate::models::{ClaudeMessage, ClaudeProject, ClaudeSession, TokenUsage};
use crate::providers::ProviderInfo;
use crate::utils::{
    build_provider_message, is_symlink, ms_to_iso, search_json_value_case_insensitive,
};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

/// Public provider id stamped on every project/session/message — unified
/// with the Copilot CLI/Desktop providers under "copilot". Per-session
/// disambiguation lives in `entrypoint = "copilot-vscode"`.
const PROVIDER_ID: &str = "copilot";
const ENTRYPOINT: &str = "copilot-vscode";

#[derive(Debug, Clone)]
struct UserDataRoot {
    path: PathBuf,
    label: &'static str,
}

/// Detect a VS Code (stable) installation that has Copilot Chat data.
pub fn detect() -> Option<ProviderInfo> {
    let roots = get_user_data_roots();
    let base = roots.first()?.path.clone();
    let is_available = roots
        .iter()
        .any(|root| root.path.join("workspaceStorage").is_dir());
    Some(ProviderInfo {
        id: PROVIDER_ID.to_string(),
        display_name: "VS Code".to_string(),
        base_path: base.to_string_lossy().to_string(),
        is_available,
    })
}

/// First available `<UserData>` for VS Code-family builds, per OS.
pub fn get_base_path() -> Option<PathBuf> {
    get_user_data_roots()
        .into_iter()
        .next()
        .map(|root| root.path)
}

pub fn get_base_paths() -> Vec<PathBuf> {
    get_user_data_roots()
        .into_iter()
        .map(|root| root.path)
        .collect()
}

fn get_user_data_roots() -> Vec<UserDataRoot> {
    let Some(home) = crate::utils::home_dir() else {
        return Vec::new();
    };

    #[cfg(target_os = "macos")]
    let candidates = [
        ("Code", "VS Code"),
        ("Code - Insiders", "VS Code Insiders"),
        ("VSCodium", "VSCodium"),
    ]
    .into_iter()
    .map(|(dir, label)| UserDataRoot {
        path: home
            .join("Library/Application Support")
            .join(dir)
            .join("User"),
        label,
    })
    .collect::<Vec<_>>();

    #[cfg(target_os = "linux")]
    let candidates = [
        ("Code", "VS Code"),
        ("Code - Insiders", "VS Code Insiders"),
        ("VSCodium", "VSCodium"),
    ]
    .into_iter()
    .map(|(dir, label)| UserDataRoot {
        path: home.join(".config").join(dir).join("User"),
        label,
    })
    .collect::<Vec<_>>();

    #[cfg(target_os = "windows")]
    let candidates = [
        ("Code", "VS Code"),
        ("Code - Insiders", "VS Code Insiders"),
        ("VSCodium", "VSCodium"),
    ]
    .into_iter()
    .map(|(dir, label)| UserDataRoot {
        path: home.join("AppData/Roaming").join(dir).join("User"),
        label,
    })
    .collect::<Vec<_>>();

    candidates
        .into_iter()
        .filter(|candidate| candidate.path.is_dir())
        .collect()
}

fn get_workspace_storage_roots() -> Result<Vec<PathBuf>, String> {
    let roots = get_base_paths()
        .into_iter()
        .map(|base| base.join("workspaceStorage"))
        .collect::<Vec<_>>();
    if roots.is_empty() {
        Err("VS Code user data directory not found".to_string())
    } else {
        Ok(roots)
    }
}

fn is_wsl_unc_path(path: &Path) -> bool {
    let path = path.to_string_lossy();
    path.starts_with(r"\\wsl.localhost\")
        || path.starts_with(r"\\wsl$\")
        || path.starts_with(r"\\?\UNC\wsl.localhost\")
        || path.starts_with(r"\\?\UNC\wsl$\")
}

fn is_within_any_root(canonical: &Path, roots: &[PathBuf]) -> bool {
    for root in roots {
        let root = match root.canonicalize() {
            Ok(root) => root,
            Err(_) => continue,
        };
        if canonical.starts_with(&root) {
            return true;
        }
    }
    false
}

fn is_wsl_workspace_storage_path(path: &Path) -> bool {
    if !is_wsl_unc_path(path) {
        return false;
    }
    let path = path.to_string_lossy().replace('/', "\\");
    [
        r"\.vscode-server\data\User\workspaceStorage\",
        r"\.vscode-server-insiders\data\User\workspaceStorage\",
        r"\.vscodium-server\data\User\workspaceStorage\",
    ]
    .iter()
    .any(|segment| path.contains(segment))
}

fn validate_workspace_path_in(
    raw: &str,
    workspace_storage_roots: &[PathBuf],
) -> Result<PathBuf, String> {
    let ws_path = raw.strip_prefix("vscode://").unwrap_or(raw);
    let path = PathBuf::from(ws_path);
    if !path.is_absolute() {
        return Err("VS Code workspace path must be absolute".to_string());
    }

    let canonical = path
        .canonicalize()
        .map_err(|e| format!("Failed to resolve VS Code workspace path: {e}"))?;

    if !is_within_any_root(&canonical, workspace_storage_roots)
        && !is_wsl_workspace_storage_path(&canonical)
    {
        return Err("VS Code workspace path is outside workspaceStorage".to_string());
    }

    Ok(canonical)
}

fn validate_session_path_in(
    raw: &str,
    workspace_storage_roots: &[PathBuf],
) -> Result<PathBuf, String> {
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err("VS Code session path must be absolute".to_string());
    }
    if !is_chat_session_file(&path) {
        return Err("VS Code session path must be a .json or .jsonl file".to_string());
    }
    if is_symlink(&path) {
        return Err("VS Code session path must not be a symlink".to_string());
    }
    if path
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        != Some("chatSessions")
    {
        return Err("VS Code session path must be inside a chatSessions directory".to_string());
    }

    let canonical = path
        .canonicalize()
        .map_err(|e| format!("Failed to resolve VS Code session path: {e}"))?;

    if !is_within_any_root(&canonical, workspace_storage_roots)
        && !is_wsl_workspace_storage_path(&canonical)
    {
        return Err("VS Code session path is outside workspaceStorage".to_string());
    }

    Ok(canonical)
}

fn validate_session_path(session_path: &str) -> Result<PathBuf, String> {
    let roots = get_workspace_storage_roots().unwrap_or_default();
    validate_session_path_in(session_path, &roots)
}

/// Chat sessions come in two formats: VS Code < 1.109 wrote one full-JSON
/// document per session (`<uuid>.json`); v1.109+ writes an append-only patch
/// log (`<uuid>.jsonl`). Old files are never migrated, so both must be read
/// (issue #444).
fn session_file_extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
}

fn is_chat_session_file(path: &Path) -> bool {
    matches!(
        session_file_extension(path).as_deref(),
        Some("json" | "jsonl")
    )
}

/// When both `<uuid>.json` and `<uuid>.jsonl` exist for one session, VS Code
/// itself reads the `.jsonl` — mirror that priority so the session doesn't
/// appear twice.
fn dedup_prefer_jsonl(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let jsonl_stems: std::collections::HashSet<std::ffi::OsString> = paths
        .iter()
        .filter(|p| session_file_extension(p).as_deref() == Some("jsonl"))
        .filter_map(|p| p.file_stem().map(std::ffi::OsStr::to_os_string))
        .collect();
    paths.retain(|p| {
        session_file_extension(p).as_deref() != Some("json")
            || !p
                .file_stem()
                .map(|stem| jsonl_stems.contains(stem))
                .unwrap_or(false)
    });
    paths
}

/// Collect the chat-session files of one `chatSessions` dir (both formats,
/// deduped), skipping symlinks and non-files. A symlinked `chatSessions`
/// directory itself is refused — following it would let a crafted workspace
/// read files outside workspaceStorage as sessions.
fn chat_session_files(chat_dir: &Path) -> Result<Vec<PathBuf>, String> {
    if is_symlink(chat_dir) {
        return Ok(Vec::new());
    }
    let mut paths: Vec<PathBuf> = fs::read_dir(chat_dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| !is_symlink(p) && p.is_file() && is_chat_session_file(p))
        .collect();
    paths.sort();
    Ok(dedup_prefer_jsonl(paths))
}

/// Resolved final state of a chat session file, whichever format it uses.
fn read_session_state(path: &Path) -> Result<Value, String> {
    let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
    if session_file_extension(path).as_deref() == Some("json") {
        // Legacy format: the document IS the final state (same shape as the
        // patch log's kind:0 snapshot `v`).
        return serde_json::from_str(&raw).map_err(|e| format!("Invalid VS Code session: {e}"));
    }
    replay_session(&raw)
}

/// One workspace folder → one project.
pub fn scan_projects() -> Result<Vec<ClaudeProject>, String> {
    let mut projects = Vec::new();
    for root in get_user_data_roots() {
        let label = (root.label != "VS Code").then_some(root.label);
        projects.extend(scan_projects_from_user_data_path(&root.path, label)?);
    }
    projects.sort_by(|a, b| b.last_modified.cmp(&a.last_modified));
    Ok(projects)
}

pub fn scan_projects_from_user_data_path(
    user_data_path: &Path,
    custom_directory_label: Option<&str>,
) -> Result<Vec<ClaudeProject>, String> {
    scan_projects_in(
        &user_data_path.join("workspaceStorage"),
        custom_directory_label,
    )
}

fn scan_projects_in(
    ws_root: &Path,
    custom_directory_label: Option<&str>,
) -> Result<Vec<ClaudeProject>, String> {
    if !ws_root.is_dir() {
        return Ok(Vec::new());
    }

    let ws_paths: Vec<PathBuf> = fs::read_dir(ws_root)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|entry| entry.path())
        .collect();

    // Probing every chatSessions/*.jsonl per workspace is I/O-heavy, so the
    // per-workspace work runs on a bounded pool. Order-preserving, and the
    // sequential loop's error semantics are kept: an unreadable chatSessions
    // dir still fails the scan (first error in input order), while workspaces
    // without usable sessions are skipped.
    let results = crate::utils::par_map_bounded(ws_paths, |ws_path| {
        scan_workspace(&ws_path, custom_directory_label)
    });

    let mut projects = Vec::new();
    for result in results {
        if let Some(project) = result? {
            projects.push(project);
        }
    }

    projects.sort_by(|a, b| b.last_modified.cmp(&a.last_modified));
    Ok(projects)
}

/// Sub-project identity for a workspace-storage dir — shared by scan and
/// search so the unified Copilot search can map hits onto merged projects.
fn project_path_for(ws_path: &Path) -> String {
    format!("vscode://{}", ws_path.to_string_lossy())
}

/// Display name for a workspace folder (its leaf, else the folder itself).
fn project_name_for(folder: &str) -> String {
    PathBuf::from(folder)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| folder.to_string())
}

/// One workspace dir → one project (`Ok(None)` = no usable chat sessions,
/// `Err` = the chatSessions dir exists but cannot be read).
fn scan_workspace(
    ws_path: &Path,
    custom_directory_label: Option<&str>,
) -> Result<Option<ClaudeProject>, String> {
    if is_symlink(ws_path) || !ws_path.is_dir() {
        return Ok(None);
    }

    let Some(folder) = read_workspace_folder(&ws_path.join("workspace.json")) else {
        return Ok(None);
    };

    let chat_dir = ws_path.join("chatSessions");
    if !chat_dir.is_dir() {
        return Ok(None);
    }

    let mut session_count = 0usize;
    let mut last_modified_ms: u64 = 0;
    let mut message_count = 0usize;

    for session_path in chat_session_files(&chat_dir)? {
        let info = match probe_session_metadata(&session_path) {
            Some(i) => i,
            None => continue,
        };
        // Empty chat panels (kind:0 with requests:[]) should not be
        // counted as sessions or contribute to the project's tally.
        if info.message_count == 0 {
            continue;
        }
        session_count += 1;
        message_count += info.message_count;
        if info.last_modified_ms > last_modified_ms {
            last_modified_ms = info.last_modified_ms;
        }
    }

    if session_count == 0 {
        return Ok(None);
    }

    let name = project_name_for(&folder);

    Ok(Some(ClaudeProject {
        name,
        path: project_path_for(ws_path),
        actual_path: folder,
        session_count,
        message_count,
        last_modified: ms_to_iso(last_modified_ms),
        git_info: None,
        provider: Some(PROVIDER_ID.to_string()),
        storage_type: None,
        custom_directory_label: custom_directory_label.map(ToString::to_string),
        entrypoint: None,
    }))
}

/// Sessions for a single workspace.
pub fn load_sessions(
    project_path: &str,
    _exclude_sidechain: bool,
) -> Result<Vec<ClaudeSession>, String> {
    let roots = get_workspace_storage_roots().unwrap_or_default();
    load_sessions_in(project_path, &roots)
}

fn load_sessions_in(
    project_path: &str,
    workspace_storage_roots: &[PathBuf],
) -> Result<Vec<ClaudeSession>, String> {
    let ws_path_buf = validate_workspace_path_in(project_path, workspace_storage_roots)?;

    let chat_dir = ws_path_buf.join("chatSessions");
    if !chat_dir.is_dir() {
        return Ok(Vec::new());
    }

    let folder = read_workspace_folder(&ws_path_buf.join("workspace.json"));
    let project_name = folder
        .as_deref()
        .and_then(|f| {
            PathBuf::from(f)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
        })
        .unwrap_or_else(|| "VS Code".to_string());

    let mut sessions = Vec::new();
    for session_path in chat_session_files(&chat_dir)? {
        let info = match probe_session_metadata(&session_path) {
            Some(i) => i,
            None => continue,
        };

        // Skip empty sessions (e.g., chat panels opened but never used).
        if info.message_count == 0 {
            continue;
        }

        sessions.push(ClaudeSession {
            session_id: session_path.to_string_lossy().to_string(),
            actual_session_id: info.session_id,
            file_path: session_path.to_string_lossy().to_string(),
            project_name: project_name.clone(),
            message_count: info.message_count,
            first_message_time: ms_to_iso(info.first_message_ms),
            last_message_time: ms_to_iso(info.last_modified_ms),
            last_modified: ms_to_iso(info.last_modified_ms),
            has_tool_use: info.has_tool_use,
            has_errors: false,
            summary: info.summary,
            is_renamed: info.is_renamed,
            provider: Some(PROVIDER_ID.to_string()),
            storage_type: None,
            entrypoint: Some(ENTRYPOINT.to_string()),
        });
    }

    sessions.sort_by(|a, b| b.last_modified.cmp(&a.last_modified));
    Ok(sessions)
}

/// Resolve the session state (patch-log replay or legacy full-JSON), then
/// convert each request into messages.
pub fn load_messages(session_path: &str) -> Result<Vec<ClaudeMessage>, String> {
    let path = validate_session_path(session_path)?;
    let state = read_session_state(&path)?;
    Ok(messages_from_state(&state))
}

/// Naive case-insensitive search across every chat session.
pub fn search(query: &str, limit: usize) -> Result<Vec<ClaudeMessage>, String> {
    let mut results = Vec::new();
    let query_lower = query.to_lowercase();
    for root in get_user_data_roots() {
        search_workspace_storage(
            &root.path.join("workspaceStorage"),
            &query_lower,
            limit,
            &mut results,
        )?;
        if results.len() >= limit {
            break;
        }
    }
    Ok(results)
}

pub fn search_from_user_data_path(
    user_data_path: &Path,
    query: &str,
    limit: usize,
) -> Result<Vec<ClaudeMessage>, String> {
    let query_lower = query.to_lowercase();
    let mut results = Vec::new();
    search_workspace_storage(
        &user_data_path.join("workspaceStorage"),
        &query_lower,
        limit,
        &mut results,
    )?;
    Ok(results)
}

fn search_workspace_storage(
    ws_root: &Path,
    query_lower: &str,
    limit: usize,
    results: &mut Vec<ClaudeMessage>,
) -> Result<(), String> {
    if !ws_root.is_dir() {
        return Ok(());
    }

    for ws_entry in fs::read_dir(ws_root).map_err(|e| e.to_string())?.flatten() {
        let ws_path = ws_entry.path();
        if is_symlink(&ws_path) || !ws_path.is_dir() {
            continue;
        }
        let chat_dir = ws_path.join("chatSessions");
        if !chat_dir.is_dir() {
            continue;
        }

        // The scan skips a workspace without a folder, so its hits belong to
        // no scanned project and keep `project_path: None`.
        let project = read_workspace_folder(&ws_path.join("workspace.json"))
            .map(|folder| (project_name_for(&folder), project_path_for(&ws_path)));

        for session_path in chat_session_files(&chat_dir)? {
            if let Ok(messages) = load_messages(&session_path.to_string_lossy()) {
                for mut msg in messages {
                    if results.len() >= limit {
                        return Ok(());
                    }
                    if let Some(content) = &msg.content {
                        if search_json_value_case_insensitive(content, query_lower) {
                            if let Some((name, path)) = &project {
                                msg.project_name = Some(name.clone());
                                msg.project_path = Some(path.clone());
                            }
                            results.push(msg);
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

// ============================================================================
// Patch log replay
// ============================================================================

/// Resolved final state of a chat session.
fn replay_session(raw: &str) -> Result<Value, String> {
    let mut lines = raw.split('\n').filter(|l| !l.trim().is_empty());

    let first = lines
        .next()
        .ok_or_else(|| "Empty VS Code session file".to_string())?;
    let header: Value =
        serde_json::from_str(first).map_err(|e| format!("Invalid VS Code session header: {e}"))?;
    if header.get("kind").and_then(Value::as_u64) != Some(0) {
        return Err("VS Code session file missing initial snapshot (kind=0)".to_string());
    }
    let mut state = header
        .get("v")
        .cloned()
        .ok_or_else(|| "VS Code session snapshot has no `v` field".to_string())?;

    for line in lines {
        let entry: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            // Tolerate truncated/corrupt trailing lines, like Codex does.
            Err(_) => continue,
        };

        let kind = entry.get("kind").and_then(Value::as_u64).unwrap_or(0);
        let Some(path) = entry.get("k").and_then(Value::as_array).cloned() else {
            continue;
        };

        match kind {
            1 => {
                if let Some(value) = entry.get("v").cloned() {
                    let _ = set_at_path(&mut state, &path, value);
                }
            }
            // kind 2 Push: `i` truncates the array to that length first
            // (the writer shortened it, e.g. a retried response); `v`, when
            // present, is appended after.
            2 => {
                let start = entry.get("i").and_then(Value::as_u64);
                let items = entry
                    .get("v")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let _ = push_at_path(&mut state, &path, start, items);
            }
            // kind 3 Delete: the writer sets the value to `undefined`, which
            // keeps an array slot (so later indices do not shift).
            3 => {
                let _ = delete_at_path(&mut state, &path);
            }
            _ => {}
        }
    }

    Ok(state)
}

/// Upper bound on array indices materialised during patch-log replay. VS Code
/// writes small sequential indices; a wildly out-of-range index indicates a
/// corrupt/truncated session file and must not drive an unbounded `push` loop.
const MAX_REPLAY_ARRAY_INDEX: usize = 1_000_000;

/// Walk to the parent of `path`, then assign `path.last()` to `value`.
fn set_at_path(state: &mut Value, path: &[Value], value: Value) -> Result<(), ()> {
    if path.is_empty() {
        *state = value;
        return Ok(());
    }
    let (last, parents) = path.split_last().expect("path non-empty here");
    let parent = traverse_mut(state, parents)?;
    match (parent, last) {
        (Value::Object(map), Value::String(key)) => {
            map.insert(key.clone(), value);
            Ok(())
        }
        (Value::Array(arr), Value::Number(n)) => {
            let idx = n.as_u64().ok_or(())? as usize;
            if idx > MAX_REPLAY_ARRAY_INDEX {
                return Err(());
            }
            while arr.len() <= idx {
                arr.push(Value::Null);
            }
            arr[idx] = value;
            Ok(())
        }
        _ => Err(()),
    }
}

/// Unset the value at `path`: an object key goes away (`undefined` is not
/// serialized); an array element becomes `null`, keeping its slot.
fn delete_at_path(state: &mut Value, path: &[Value]) -> Result<(), ()> {
    let (last, parents) = path.split_last().ok_or(())?;
    let parent = traverse_mut(state, parents)?;
    match (parent, last) {
        (Value::Object(map), Value::String(key)) => {
            map.remove(key);
            Ok(())
        }
        (Value::Array(arr), Value::Number(n)) => {
            let idx = n.as_u64().ok_or(())? as usize;
            if let Some(slot) = arr.get_mut(idx) {
                *slot = Value::Null;
            }
            Ok(())
        }
        _ => Err(()),
    }
}

/// Truncate the array at `path` to `start` (when given), then append every
/// item (creating arrays/maps as needed).
fn push_at_path(
    state: &mut Value,
    path: &[Value],
    start: Option<u64>,
    items: &[Value],
) -> Result<(), ()> {
    let target = traverse_mut(state, path)?;
    if !target.is_array() {
        *target = Value::Array(Vec::new());
    }
    let arr = target.as_array_mut().ok_or(())?;
    if let Some(start) = start {
        let start = usize::try_from(start).map_err(|_| ())?;
        if start > MAX_REPLAY_ARRAY_INDEX {
            return Err(());
        }
        // `arr.length = i` also grows the array with holes.
        arr.resize(start, Value::Null);
    }
    arr.extend(items.iter().cloned());
    Ok(())
}

/// Walk `path` mutably, materialising missing intermediates.
fn traverse_mut<'a>(mut state: &'a mut Value, path: &[Value]) -> Result<&'a mut Value, ()> {
    for seg in path {
        state = match (state, seg) {
            (Value::Object(map), Value::String(key)) => map
                .entry(key.clone())
                .or_insert(Value::Object(serde_json::Map::default())),
            (Value::Array(arr), Value::Number(n)) => {
                let idx = n.as_u64().ok_or(())? as usize;
                if idx > MAX_REPLAY_ARRAY_INDEX {
                    return Err(());
                }
                while arr.len() <= idx {
                    arr.push(Value::Null);
                }
                &mut arr[idx]
            }
            _ => return Err(()),
        };
    }
    Ok(state)
}

// ============================================================================
// State → ClaudeMessage[]
// ============================================================================

fn messages_from_state(state: &Value) -> Vec<ClaudeMessage> {
    let session_id = state
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let creation_ms = state
        .get("creationDate")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let base_timestamp = ms_to_iso(creation_ms);

    let requests = match state.get("requests").and_then(Value::as_array) {
        Some(r) => r,
        None => return Vec::new(),
    };

    let mut messages = Vec::with_capacity(requests.len() * 2);
    let mut counter: u64 = 0;

    for (idx, req) in requests.iter().enumerate() {
        let req_ts = req
            .get("timestamp")
            .and_then(Value::as_u64)
            .map(ms_to_iso)
            .unwrap_or_else(|| base_timestamp.clone());

        if let Some(text) = extract_user_text(req) {
            counter += 1;
            let uuid = req
                .get("requestId")
                .and_then(Value::as_str)
                .map(String::from)
                .unwrap_or_else(|| format!("vscode-req-{idx}-{counter}"));
            let content = serde_json::json!([{ "type": "text", "text": text }]);
            messages.push(build_provider_message(
                PROVIDER_ID,
                uuid,
                &session_id,
                req_ts.clone(),
                "user",
                Some("user"),
                Some(content),
                None,
            ));
        }

        if let Some(assistant) =
            build_assistant_message(req, idx, &session_id, &req_ts, &mut counter)
        {
            messages.push(assistant);
        }
    }

    messages
}

fn extract_user_text(req: &Value) -> Option<String> {
    let msg = req.get("message")?;
    if let Some(text) = msg.get("text").and_then(Value::as_str) {
        if !text.is_empty() {
            return Some(text.to_string());
        }
    }
    // Fallback: stitch together text parts.
    let parts = msg.get("parts").and_then(Value::as_array)?;
    let joined = parts
        .iter()
        .filter_map(|p| {
            let kind = p.get("kind").and_then(Value::as_str).unwrap_or("");
            if kind == "text" {
                p.get("text").and_then(Value::as_str).map(str::to_string)
            } else {
                None
            }
        })
        .collect::<String>();
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn build_assistant_message(
    req: &Value,
    idx: usize,
    session_id: &str,
    timestamp: &str,
    counter: &mut u64,
) -> Option<ClaudeMessage> {
    let response = req.get("response").and_then(Value::as_array)?;
    let mut blocks: Vec<Value> = Vec::new();
    let mut tool_use_block: Option<Value> = None;

    for part in response {
        let kind = part.get("kind").and_then(Value::as_str);
        match kind {
            None => {
                // Plain markdown content: just a {value, …} object.
                if let Some(text) = part.get("value").and_then(Value::as_str) {
                    if !text.is_empty() {
                        blocks.push(serde_json::json!({ "type": "text", "text": text }));
                    }
                }
            }
            Some("thinking") => {
                let text = thinking_text(part);
                // Skip empty/encrypted-only thinking blobs; render visible text only.
                if !text.is_empty() {
                    blocks.push(serde_json::json!({
                        "type": "thinking",
                        "thinking": text,
                    }));
                }
            }
            Some("toolInvocationSerialized") => {
                let tool_id = part
                    .get("toolId")
                    .and_then(Value::as_str)
                    .unwrap_or("tool")
                    .to_string();
                let call_id = part
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| {
                        *counter += 1;
                        format!("vscode-tool-{idx}-{counter}")
                    });
                let is_complete = part
                    .get("isComplete")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);

                let tool_use = serde_json::json!({
                    "type": "tool_use",
                    "id": call_id,
                    "name": tool_id,
                    "input": tool_input(part),
                });
                if tool_use_block.is_none() {
                    tool_use_block = Some(tool_use.clone());
                }
                blocks.push(tool_use);

                if let Some(result) = is_complete.then(|| tool_result(part)).flatten() {
                    let mut block = serde_json::json!({
                        "type": "tool_result",
                        "tool_use_id": call_id,
                        "content": result.text,
                    });
                    if result.is_error {
                        block["is_error"] = Value::Bool(true);
                    }
                    blocks.push(block);
                }
            }
            Some("progressTaskSerialized") => {
                if let Some(text) = part
                    .get("content")
                    .and_then(|c| c.get("value"))
                    .and_then(Value::as_str)
                {
                    if !text.is_empty() {
                        blocks.push(serde_json::json!({ "type": "text", "text": text }));
                    }
                }
            }
            // Unknown / non-renderable kinds (including "inlineReference" and
            // "mcpServersStarting") are intentionally skipped.
            Some(_) => {}
        }
    }

    if blocks.is_empty() {
        return None;
    }

    *counter += 1;
    let uuid = req
        .get("responseId")
        .and_then(Value::as_str)
        .map(String::from)
        .unwrap_or_else(|| format!("vscode-resp-{idx}-{counter}"));

    let model = resolve_request_model(req);
    let usage = extract_request_usage(req);
    let duration_ms = req.get("elapsedMs").and_then(Value::as_u64);

    let mut msg = build_provider_message(
        PROVIDER_ID,
        uuid,
        session_id,
        timestamp.to_string(),
        "assistant",
        Some("assistant"),
        Some(Value::Array(blocks)),
        model,
    );
    msg.tool_use = tool_use_block;
    msg.usage = usage;
    msg.duration_ms = duration_ms;
    Some(msg)
}

/// Text of a `string | IMarkdownString` field, when not empty.
fn markdown_text(value: Option<&Value>) -> Option<&str> {
    let value = value?;
    value
        .as_str()
        .or_else(|| value.get("value").and_then(Value::as_str))
        .filter(|text| !text.is_empty())
}

/// `IChatThinkingPart.value`: a string, or chunks VS Code joins with `''`.
fn thinking_text(part: &Value) -> String {
    match part.get("value") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(chunks)) => chunks.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

/// Arguments of a serialized tool call. The `invocationMessage` sentence
/// ("Running `ls`") is only a fallback: the command a terminal call ran is
/// in `toolSpecificData.commandLine`, other tools keep `rawInput`, and an
/// MCP call's input is in `resultDetails.input`.
fn tool_input(part: &Value) -> Value {
    let data = part.get("toolSpecificData");
    let kind = data.and_then(|d| d.get("kind")).and_then(Value::as_str);
    let mut input = serde_json::Map::new();
    match (kind, data) {
        (Some("terminal"), Some(data)) => {
            // The order VS Code shows the command in (runInTerminalTool.ts).
            let line = data.get("commandLine");
            if let Some(command) = ["forDisplay", "userEdited", "toolEdited", "original"]
                .iter()
                .find_map(|key| line.and_then(|l| l.get(*key)).and_then(Value::as_str))
            {
                input.insert("command".into(), Value::String(command.to_string()));
            }
        }
        (Some("input"), Some(data)) => match data.get("rawInput") {
            Some(Value::Object(raw)) => return Value::Object(raw.clone()),
            Some(Value::Null) | None => {}
            Some(raw) => {
                input.insert("input".into(), raw.clone());
            }
        },
        (Some("simpleToolInvocation"), Some(data)) => {
            if let Some(text) = data.get("input").and_then(Value::as_str) {
                input.insert("input".into(), Value::String(text.to_string()));
            }
        }
        (Some("subagent"), Some(data)) => {
            for key in ["agentName", "description", "prompt"] {
                if let Some(text) = data.get(key).and_then(Value::as_str) {
                    input.insert(key.into(), Value::String(text.to_string()));
                }
            }
        }
        _ => {}
    }
    if input.is_empty() {
        // JSON for most tools; `inputLanguage` may name another language
        // (a shell command), kept as text.
        if let Some(text) = part
            .get("resultDetails")
            .and_then(|d| d.get("input"))
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            return match serde_json::from_str(text) {
                Ok(Value::Object(raw)) => Value::Object(raw),
                _ => serde_json::json!({ "input": text }),
            };
        }
    }
    if input.is_empty() {
        if let Some(text) = markdown_text(part.get("invocationMessage")) {
            input.insert("message".into(), Value::String(text.to_string()));
        }
    }
    Value::Object(input)
}

struct ToolResult {
    text: String,
    is_error: bool,
}

/// Output of a serialized tool call: the terminal output, the tool's own
/// output or result details, else the `pastTenseMessage` sentence. A
/// `resultError`, a failed MCP call or a non-zero exit code marks it failed.
fn tool_result(part: &Value) -> Option<ToolResult> {
    let data = part.get("toolSpecificData");
    let kind = data.and_then(|d| d.get("kind")).and_then(Value::as_str);
    let details = part.get("resultDetails");
    let error = part.get("resultError");
    let error_text = error.and_then(Value::as_str).filter(|e| !e.is_empty());
    let mut is_error = error_text.is_some()
        || error.and_then(Value::as_bool) == Some(true)
        || details
            .and_then(|d| d.get("isError"))
            .and_then(Value::as_bool)
            == Some(true);

    let mut text = match (kind, data) {
        (Some("terminal"), Some(data)) => {
            let exit_code = data
                .get("terminalCommandState")
                .and_then(|s| s.get("exitCode"))
                .and_then(Value::as_i64);
            is_error |= exit_code.is_some_and(|code| code != 0);
            data.get("terminalCommandOutput")
                .and_then(|o| o.get("text"))
                .and_then(Value::as_str)
                .map(str::to_string)
        }
        (Some("simpleToolInvocation"), Some(data)) => {
            data.get("output").and_then(Value::as_str).map(String::from)
        }
        (Some("subagent"), Some(data)) => {
            is_error |= data.get("isError").and_then(Value::as_bool) == Some(true);
            data.get("result").and_then(Value::as_str).map(String::from)
        }
        _ => None,
    }
    .filter(|text| !text.is_empty());

    if text.is_none() {
        text = match details {
            // IToolResultInputOutputDetails (MCP and extension tools).
            Some(Value::Object(d)) if d.get("output").is_some_and(Value::is_array) => {
                let parts: Vec<String> = d["output"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(input_output_text)
                    .collect();
                Some(parts.join("\n"))
            }
            // The files and locations a tool read or found.
            Some(Value::Array(items)) => {
                let paths: Vec<&str> = items.iter().filter_map(resource_path).collect();
                let mut lines: Vec<&str> = markdown_text(part.get("pastTenseMessage"))
                    .into_iter()
                    .collect();
                lines.extend(paths);
                Some(lines.join("\n"))
            }
            _ => None,
        }
        .filter(|text| !text.is_empty());
    }

    // A failure with nothing to show still reports that it failed.
    let text = text
        .or_else(|| error_text.map(String::from))
        .or_else(|| markdown_text(part.get("pastTenseMessage")).map(String::from))
        .or_else(|| is_error.then(|| "The tool call failed.".to_string()))?;
    Some(ToolResult { text, is_error })
}

/// One `ToolInputOutputEmbedded` / `ToolInputOutputReference` as text.
fn input_output_text(item: &Value) -> Option<String> {
    match item.get("type").and_then(Value::as_str)? {
        "embed" if item.get("isText").and_then(Value::as_bool) == Some(true) => {
            item.get("value").and_then(Value::as_str).map(String::from)
        }
        // Base64 data (an image, a binary file) is not text to show.
        "embed" => Some(format!(
            "[{} data]",
            item.get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or("binary")
        )),
        "ref" => item.get("uri").and_then(resource_path).map(String::from),
        _ => None,
    }
}

/// Path of a serialized `URI` or `Location` (`{ uri, range }`).
fn resource_path(value: &Value) -> Option<&str> {
    let uri = value.get("uri").unwrap_or(value);
    uri.get("fsPath")
        .or_else(|| uri.get("path"))
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
}

/// Read a token count as `u32`. Negative, fractional, and non-numeric values
/// are ignored; counts beyond `u32::MAX` saturate.
fn token_count(value: Option<&Value>) -> Option<u32> {
    let n = value?.as_u64()?;
    Some(u32::try_from(n).unwrap_or(u32::MAX))
}

/// Read `result.<section>.<key>` as a token count.
fn result_token_count(req: &Value, section: &str, key: &str) -> Option<u32> {
    token_count(req.get("result")?.get(section)?.get(key))
}

/// Token usage for one request. Each count is looked up on its own, so a
/// source missing one count does not hide the other count from a later
/// source:
/// - input: `result.usage.promptTokens` → `result.metadata.promptTokens`.
/// - output: `result.usage.completionTokens` → `result.metadata.outputTokens`
///   → top-level `completionTokens` (older builds, output only).
///
/// These counts cover only the *last* model call of the request, not the
/// whole turn. In agent mode one request calls the model once per entry in
/// `result.metadata.toolCallRounds` (each tool call plus the final answer),
/// but `result.usage` describes just the final call: in a real session with
/// 21 rounds it held 24,262 prompt / 370 completion tokens, and its
/// `promptTokenDetails` matched that one call's context window. They are
/// stored as-is, so any cost derived from them is a lower bound for turns
/// that used tools.
///
/// Cache counts are left unset: Copilot reports prompt composition only as
/// percentages (`promptTokenDetails`), which cannot be turned into billed
/// cache reads without guessing.
fn extract_request_usage(req: &Value) -> Option<TokenUsage> {
    let input_tokens = result_token_count(req, "usage", "promptTokens")
        .or_else(|| result_token_count(req, "metadata", "promptTokens"));
    let output_tokens = result_token_count(req, "usage", "completionTokens")
        .or_else(|| result_token_count(req, "metadata", "outputTokens"))
        .or_else(|| token_count(req.get("completionTokens")));
    if input_tokens.is_none() && output_tokens.is_none() {
        return None;
    }

    Some(TokenUsage {
        input_tokens,
        output_tokens,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
        reasoning_tokens: None,
        service_tier: None,
        ..Default::default()
    })
}

/// The model a request ran on. In Auto mode `modelId` is `copilot/auto`, and
/// the model Copilot actually picked appears only in `result.details` as
/// `"<display name> • <multiplier>x"` (e.g. `"Claude Haiku 4.5 • 1x"`). That
/// display name is turned into `copilot/<slug>` (`copilot/claude-haiku-4.5`),
/// the same shape as an explicitly chosen model (`copilot/gpt-5`), so
/// per-model stats do not split one model into two rows. Anything else keeps
/// `modelId` unchanged.
fn resolve_request_model(req: &Value) -> Option<String> {
    let model_id = req.get("modelId").and_then(Value::as_str)?;
    let is_auto = model_id
        .rsplit('/')
        .next()
        .is_some_and(|last| last.eq_ignore_ascii_case("auto"));
    if is_auto {
        if let Some(slug) = req
            .get("result")
            .and_then(|r| r.get("details"))
            .and_then(Value::as_str)
            .and_then(model_slug_from_details)
        {
            return Some(format!("copilot/{slug}"));
        }
    }
    Some(model_id.to_string())
}

/// `"Claude Haiku 4.5 • 1x"` → `"claude-haiku-4.5"`. Returns `None` unless the
/// text is a single display name followed by a `• <number>x` multiplier.
/// A trailing parenthetical (`"Claude Sonnet 4.5 (Preview)"`) is dropped, and
/// a display name of `"Auto"` is not a resolved model, so it yields `None`.
fn model_slug_from_details(details: &str) -> Option<String> {
    let (name, multiplier) = details.rsplit_once('\u{2022}')?;
    let multiplier = multiplier.trim().strip_suffix(['x', 'X'])?;
    let is_number = multiplier.chars().any(|c| c.is_ascii_digit())
        && multiplier.chars().all(|c| c.is_ascii_digit() || c == '.')
        && multiplier.parse::<f64>().is_ok();
    if !is_number {
        return None;
    }
    let mut name = name.trim();
    if name.ends_with(')') {
        if let Some(open) = name.rfind('(') {
            name = name[..open].trim_end();
        }
    }
    if name.is_empty() || name.contains('\u{2022}') || name.eq_ignore_ascii_case("auto") {
        return None;
    }
    Some(
        name.split_whitespace()
            .collect::<Vec<_>>()
            .join("-")
            .to_lowercase(),
    )
}

// ============================================================================
// Helpers shared with cursor.rs (kept private to avoid a cross-cutting refactor)
// ============================================================================

fn read_workspace_folder(workspace_json_path: &Path) -> Option<String> {
    let data = fs::read_to_string(workspace_json_path).ok()?;
    let json: Value = serde_json::from_str(&data).ok()?;
    // Single-folder windows store `folder`; multi-root windows store
    // `workspace` (the `.code-workspace` file URI) instead — without the
    // fallback those workspaces were skipped entirely (issue #444).
    let folder = json
        .get("folder")
        .and_then(Value::as_str)
        .or_else(|| json.get("workspace").and_then(Value::as_str))?;
    folder.strip_prefix("file://").map(|s| {
        let path = if s.len() > 2 && s.as_bytes()[2] == b':' {
            // Windows drive letter (file:///C:/…)
            &s[1..]
        } else {
            s
        };
        percent_decode(path)
    })
}

fn percent_decode(input: &str) -> String {
    let mut buf = Vec::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&input[i + 1..i + 3], 16) {
                buf.push(byte);
                i += 3;
                continue;
            }
        }
        buf.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(buf).unwrap_or_else(|_| input.to_string())
}

struct SessionMetadata {
    session_id: String,
    message_count: usize,
    first_message_ms: u64,
    last_modified_ms: u64,
    has_tool_use: bool,
    summary: Option<String>,
    /// The chat has a title of its own (`customTitle`); `summary` is it.
    is_renamed: bool,
}

/// Cheap metadata probe — replays the patch log and walks the final state once.
fn probe_session_metadata(session_path: &Path) -> Option<SessionMetadata> {
    let state = read_session_state(session_path).ok()?;

    let session_id = state
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let creation_ms = state
        .get("creationDate")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let last_message_ms = state
        .get("lastMessageDate")
        .and_then(Value::as_u64)
        .unwrap_or(creation_ms);

    let mut message_count = 0usize;
    let mut has_tool_use = false;
    // The chat's own title (`hasCustomTitle`), set by a rename or by VS Code.
    let custom_title = state
        .get("customTitle")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty());
    let mut summary: Option<String> = custom_title.map(String::from);

    if let Some(requests) = state.get("requests").and_then(Value::as_array) {
        for req in requests {
            if let Some(text) = extract_user_text(req) {
                message_count += 1;
                if summary.is_none() && !text.is_empty() {
                    summary = Some(truncate_preview(&text, 200));
                }
            }
            if let Some(response) = req.get("response").and_then(Value::as_array) {
                let is_tool = |part: &Value| {
                    part.get("kind").and_then(Value::as_str) == Some("toolInvocationSerialized")
                };
                has_tool_use |= response.iter().any(is_tool);
                let any_visible = response.iter().any(|part| {
                    let kind = part.get("kind").and_then(Value::as_str);
                    match kind {
                        None => part
                            .get("value")
                            .and_then(Value::as_str)
                            .map(|s| !s.is_empty())
                            .unwrap_or(false),
                        Some("thinking") => !thinking_text(part).is_empty(),
                        Some("toolInvocationSerialized") => true,
                        Some("progressTaskSerialized") => part
                            .get("content")
                            .and_then(|c| c.get("value"))
                            .and_then(Value::as_str)
                            .map(|s| !s.is_empty())
                            .unwrap_or(false),
                        _ => false,
                    }
                });
                if any_visible {
                    message_count += 1;
                }
            }
        }
    }

    Some(SessionMetadata {
        session_id,
        message_count,
        first_message_ms: creation_ms,
        last_modified_ms: last_message_ms.max(creation_ms),
        has_tool_use,
        summary,
        is_renamed: custom_title.is_some(),
    })
}

fn truncate_preview(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((idx, _)) => format!("{}...", &text[..idx]),
        None => text.to_string(),
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn build_log(initial: Value, patches: &[Value]) -> String {
        let mut lines = vec![json!({"kind": 0, "v": initial}).to_string()];
        for p in patches {
            lines.push(p.to_string());
        }
        lines.join("\n")
    }

    #[test]
    fn replay_applies_set_patches() {
        let log = build_log(
            json!({"sessionId": "abc", "requests": [], "creationDate": 1000}),
            &[
                json!({"kind": 1, "k": ["customTitle"], "v": "Hello"}),
                json!({"kind": 1, "k": ["creationDate"], "v": 2000}),
            ],
        );
        let state = replay_session(&log).unwrap();
        assert_eq!(state["customTitle"], "Hello");
        assert_eq!(state["creationDate"], 2000);
    }

    #[test]
    fn replay_applies_array_appends() {
        let log = build_log(
            json!({"sessionId": "abc", "requests": []}),
            &[
                json!({
                    "kind": 2,
                    "k": ["requests"],
                    "v": [{
                        "message": {"text": "hi"},
                        "response": [{"value": "hello"}],
                        "requestId": "r1",
                        "modelId": "copilot/gpt-5",
                        "timestamp": 5000
                    }]
                }),
                json!({
                    "kind": 2,
                    "k": ["requests", 0, "response"],
                    "v": [{"kind": "thinking", "value": "thoughts"}]
                }),
                json!({
                    "kind": 1,
                    "k": ["requests", 0, "completionTokens"],
                    "v": 17
                }),
            ],
        );
        let state = replay_session(&log).unwrap();
        let req = &state["requests"][0];
        assert_eq!(req["message"]["text"], "hi");
        assert_eq!(req["response"].as_array().unwrap().len(), 2);
        assert_eq!(req["completionTokens"], 17);
    }

    #[test]
    fn replay_skips_corrupt_trailing_line() {
        let log = format!(
            "{}\n{}\n{}",
            json!({"kind": 0, "v": {"sessionId": "abc", "requests": [], "creationDate": 1}}),
            json!({"kind": 1, "k": ["customTitle"], "v": "Hello"}),
            "garbage line"
        );
        let state = replay_session(&log).unwrap();
        assert_eq!(state["customTitle"], "Hello");
    }

    #[test]
    fn messages_render_user_assistant_pair() {
        let state = json!({
            "sessionId": "sess-1",
            "creationDate": 1700000000000u64,
            "requests": [{
                "requestId": "req-1",
                "responseId": "resp-1",
                "modelId": "copilot/auto",
                "completionTokens": 42,
                "elapsedMs": 1200,
                "timestamp": 1700000005000u64,
                "message": {"text": "What is foo?"},
                "response": [
                    {"value": "Foo is bar."},
                    {"kind": "thinking", "value": "reasoning…"},
                    {"kind": "toolInvocationSerialized",
                        "toolId": "copilot_readFile",
                        "toolCallId": "tc-1",
                        "isComplete": true,
                        "invocationMessage": {"value": "Reading foo.txt"},
                        "pastTenseMessage": {"value": "Read foo.txt"}
                    }
                ]
            }]
        });
        let msgs = messages_from_state(&state);
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].message_type, "user");
        assert_eq!(msgs[0].provider.as_deref(), Some("copilot"));
        let user_blocks = msgs[0].content.as_ref().unwrap().as_array().unwrap();
        assert_eq!(user_blocks[0]["text"], "What is foo?");

        assert_eq!(msgs[1].message_type, "assistant");
        assert_eq!(msgs[1].model.as_deref(), Some("copilot/auto"));
        assert_eq!(
            msgs[1].usage.as_ref().and_then(|u| u.output_tokens),
            Some(42)
        );
        assert_eq!(msgs[1].duration_ms, Some(1200));
        let kinds: Vec<&str> = msgs[1]
            .content
            .as_ref()
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["type"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(kinds, vec!["text", "thinking", "tool_use", "tool_result"]);
        let blocks = msgs[1].content.as_ref().unwrap().as_array().unwrap();
        assert_eq!(blocks[2]["id"], "tc-1");
        assert_eq!(blocks[3]["tool_use_id"], "tc-1");
        assert!(msgs[1].tool_use.is_some());
    }

    #[test]
    fn messages_pair_generated_tool_call_ids() {
        let state = json!({
            "sessionId": "sess-1",
            "creationDate": 1700000000000u64,
            "requests": [{
                "requestId": "req-1",
                "responseId": "resp-1",
                "message": {"text": "Read the file"},
                "response": [{
                    "kind": "toolInvocationSerialized",
                    "toolId": "copilot_readFile",
                    "isComplete": true,
                    "invocationMessage": {"value": "Reading foo.txt"},
                    "pastTenseMessage": {"value": "Read foo.txt"}
                }]
            }]
        });

        let msgs = messages_from_state(&state);
        let blocks = msgs[1].content.as_ref().unwrap().as_array().unwrap();
        assert_eq!(blocks[0]["type"], "tool_use");
        assert_eq!(blocks[1]["type"], "tool_result");
        assert_eq!(blocks[0]["id"], blocks[1]["tool_use_id"]);
        assert_eq!(blocks[0]["id"], "vscode-tool-0-2");
    }

    #[test]
    fn probe_counts_progress_task_responses_as_visible() {
        let tmp = tempfile::TempDir::new().unwrap();
        let session_path = tmp.path().join("progress.jsonl");
        fs::write(
            &session_path,
            json!({"kind": 0, "v": {
                "sessionId": "progress-1111-1111-1111-111111111111",
                "creationDate": 1779490058917u64,
                "requests": [{
                    "response": [{
                        "kind": "progressTaskSerialized",
                        "content": {"value": "Working..."}
                    }]
                }]
            }})
            .to_string(),
        )
        .unwrap();

        let metadata = probe_session_metadata(&session_path).unwrap();
        assert_eq!(metadata.message_count, 1);
    }

    #[test]
    fn read_workspace_folder_decodes_uri() {
        let tmp = tempfile::TempDir::new().unwrap();
        let ws_json = tmp.path().join("workspace.json");
        fs::write(&ws_json, r#"{"folder":"file:///Users/me/my%20project"}"#).unwrap();
        assert_eq!(
            read_workspace_folder(&ws_json).as_deref(),
            Some("/Users/me/my project")
        );
    }

    #[test]
    fn header_without_kind_zero_errors() {
        let log = json!({"kind": 1, "k": ["x"], "v": 1}).to_string();
        assert!(replay_session(&log).is_err());
    }

    #[test]
    fn load_sessions_skips_empty_chat_panels() {
        let tmp = tempfile::TempDir::new().unwrap();
        let chat_dir = tmp.path().join("chatSessions");
        fs::create_dir_all(&chat_dir).unwrap();
        fs::write(
            tmp.path().join("workspace.json"),
            r#"{"folder":"file:///Users/me/repo"}"#,
        )
        .unwrap();

        // Empty panel: only kind:0 header with requests:[]
        fs::write(
            chat_dir.join("empty-1111-1111-1111-111111111111.jsonl"),
            json!({"kind": 0, "v": {
                "sessionId": "empty-1111-1111-1111-111111111111",
                "creationDate": 1779490058917u64,
                "requests": []
            }})
            .to_string(),
        )
        .unwrap();

        // Used session with at least one user request.
        let header = json!({"kind": 0, "v": {
            "sessionId": "used-2222-2222-2222-222222222222",
            "creationDate": 1779490058917u64,
            "requests": [{
                "message": {"text": "hello"},
                "response": []
            }]
        }})
        .to_string();
        fs::write(
            chat_dir.join("used-2222-2222-2222-222222222222.jsonl"),
            header,
        )
        .unwrap();

        let roots = vec![tmp.path().to_path_buf()];
        let sessions = load_sessions_in(&tmp.path().to_string_lossy(), &roots).unwrap();
        let ids: Vec<&str> = sessions
            .iter()
            .map(|s| s.actual_session_id.as_str())
            .collect();
        assert!(
            ids.iter().any(|id| id.starts_with("used-")),
            "non-empty session must surface: {ids:?}",
        );
        assert!(
            !ids.iter().any(|id| id.starts_with("empty-")),
            "empty chat panel must be skipped: {ids:?}",
        );
    }

    #[test]
    fn scan_projects_excludes_workspaces_with_only_empty_panels() {
        let ws_root = tempfile::TempDir::new().unwrap();

        // Workspace 1: only empty chat panels.
        let ws1 = ws_root.path().join("hash-empty");
        let chat1 = ws1.join("chatSessions");
        fs::create_dir_all(&chat1).unwrap();
        fs::write(
            ws1.join("workspace.json"),
            r#"{"folder":"file:///Users/me/empty-repo"}"#,
        )
        .unwrap();
        fs::write(
            chat1.join("empty-aaaa-aaaa-aaaa-aaaaaaaaaaaa.jsonl"),
            json!({"kind": 0, "v": {
                "sessionId": "empty-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                "creationDate": 1779490058917u64,
                "requests": []
            }})
            .to_string(),
        )
        .unwrap();

        // Workspace 2: one empty panel + one used session.
        let ws2 = ws_root.path().join("hash-used");
        let chat2 = ws2.join("chatSessions");
        fs::create_dir_all(&chat2).unwrap();
        fs::write(
            ws2.join("workspace.json"),
            r#"{"folder":"file:///Users/me/used-repo"}"#,
        )
        .unwrap();
        fs::write(
            chat2.join("empty-bbbb-bbbb-bbbb-bbbbbbbbbbbb.jsonl"),
            json!({"kind": 0, "v": {
                "sessionId": "empty-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
                "creationDate": 1779490058917u64,
                "requests": []
            }})
            .to_string(),
        )
        .unwrap();
        fs::write(
            chat2.join("used-cccc-cccc-cccc-cccccccccccc.jsonl"),
            json!({"kind": 0, "v": {
                "sessionId": "used-cccc-cccc-cccc-cccccccccccc",
                "creationDate": 1779490058917u64,
                "requests": [{
                    "message": {"text": "hello"},
                    "response": []
                }]
            }})
            .to_string(),
        )
        .unwrap();

        let projects = scan_projects_in(ws_root.path(), None).unwrap();
        let names: Vec<&str> = projects.iter().map(|p| p.name.as_str()).collect();
        assert!(
            !names.contains(&"empty-repo"),
            "workspace with only empty panels must be skipped: {names:?}",
        );
        let used = projects
            .iter()
            .find(|p| p.name == "used-repo")
            .expect("used-repo project must be present");
        assert_eq!(
            used.session_count, 1,
            "session count must exclude the empty panel",
        );
    }

    /// `<UserData>` of stable VS Code under `home`, as [`user_data_roots`]
    /// resolves it on this OS.
    fn native_user_data(home: &Path) -> PathBuf {
        if cfg!(target_os = "macos") {
            home.join("Library/Application Support/Code/User")
        } else if cfg!(target_os = "windows") {
            home.join("AppData/Roaming/Code/User")
        } else {
            home.join(".config/Code/User")
        }
    }

    /// One workspace whose single session's user prompt is `text`.
    fn write_workspace(ws_root: &Path, hash: &str, folder: &str, text: &str) {
        let chat = ws_root.join(hash).join("chatSessions");
        fs::create_dir_all(&chat).unwrap();
        fs::write(
            ws_root.join(hash).join("workspace.json"),
            json!({ "folder": format!("file://{folder}") }).to_string(),
        )
        .unwrap();
        let session_id = format!("{hash}-1111-1111-1111-111111111111");
        fs::write(
            chat.join(format!("{session_id}.jsonl")),
            json!({"kind": 0, "v": {
                "sessionId": session_id,
                "creationDate": 1779490058917u64,
                "requests": [{ "message": {"text": text}, "response": [] }]
            }})
            .to_string(),
        )
        .unwrap();
    }

    #[test]
    #[serial_test::serial]
    fn search_hits_carry_scanned_project_path_for_same_named_folders() {
        let home = crate::test_utils::SandboxHome::new();
        let ws_root = native_user_data(home.path()).join("workspaceStorage");
        write_workspace(&ws_root, "hash-a", "/work/client-a/app", "needle a");
        write_workspace(&ws_root, "hash-b", "/work/client-b/app", "needle b");

        let projects = scan_projects().unwrap();
        let path_of = |folder: &str| {
            projects
                .iter()
                .find(|p| p.actual_path == folder)
                .map(|p| p.path.clone())
                .unwrap()
        };
        let a = path_of("/work/client-a/app");
        let b = path_of("/work/client-b/app");
        assert_ne!(a, b);

        let hits = search("needle", 10).unwrap();
        assert_eq!(hits.len(), 2);
        for hit in &hits {
            let text = hit.content.as_ref().unwrap().to_string();
            let expected = if text.contains("needle a") { &a } else { &b };
            assert_eq!(hit.project_path.as_ref(), Some(expected));
            assert_eq!(hit.project_name.as_deref(), Some("app"));
        }
    }

    #[test]
    fn path_validation_rejects_paths_outside_workspace_storage() {
        let ws_root = tempfile::TempDir::new().unwrap();
        let workspace = ws_root.path().join("hash-used");
        let chat_dir = workspace.join("chatSessions");
        fs::create_dir_all(&chat_dir).unwrap();
        let session_path = chat_dir.join("session-1111-1111-1111-111111111111.jsonl");
        fs::write(
            &session_path,
            json!({"kind": 0, "v": {"sessionId": "session-1111-1111-1111-111111111111", "requests": []}})
                .to_string(),
        )
        .unwrap();

        let outside = tempfile::TempDir::new().unwrap();
        let outside_workspace = outside.path().join("workspace");
        let outside_chat_dir = outside_workspace.join("chatSessions");
        fs::create_dir_all(&outside_chat_dir).unwrap();
        let outside_session = outside_chat_dir.join("outside-1111-1111-1111-111111111111.jsonl");
        fs::write(&outside_session, "{}").unwrap();

        let roots = vec![ws_root.path().to_path_buf()];
        assert!(validate_workspace_path_in(&workspace.to_string_lossy(), &roots).is_ok());
        assert!(validate_session_path_in(&session_path.to_string_lossy(), &roots).is_ok());
        assert!(validate_workspace_path_in(&outside_workspace.to_string_lossy(), &roots).is_err());
        assert!(validate_session_path_in(&outside_session.to_string_lossy(), &roots).is_err());
    }

    /// Legacy (< VS Code 1.109) sessions are single full-JSON documents, never
    /// migrated to the newer patch-log format — they must still surface (#444).
    #[test]
    fn legacy_json_sessions_are_discovered_and_loaded() {
        let ws_root = tempfile::TempDir::new().unwrap();
        let ws = ws_root.path().join("hash-legacy");
        let chat = ws.join("chatSessions");
        fs::create_dir_all(&chat).unwrap();
        fs::write(
            ws.join("workspace.json"),
            r#"{"folder":"file:///Users/me/legacy-repo"}"#,
        )
        .unwrap();
        let session_path = chat.join("legacy-1111-1111-1111-111111111111.json");
        fs::write(
            &session_path,
            json!({
                "version": 3,
                "sessionId": "legacy-1111-1111-1111-111111111111",
                "creationDate": 1751700000000u64,
                "lastMessageDate": 1751700005000u64,
                "requests": [{
                    "requestId": "req-1",
                    "timestamp": 1751700005000u64,
                    "message": {"text": "hello from 2025"},
                    "response": [{"value": "hi!"}]
                }]
            })
            .to_string(),
        )
        .unwrap();

        let projects = scan_projects_in(ws_root.path(), None).unwrap();
        assert_eq!(projects.len(), 1, "legacy .json workspace must surface");
        assert_eq!(projects[0].name, "legacy-repo");
        assert_eq!(projects[0].session_count, 1);

        let roots = vec![ws_root.path().to_path_buf()];
        let sessions = load_sessions_in(&ws.to_string_lossy(), &roots).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(
            sessions[0].actual_session_id,
            "legacy-1111-1111-1111-111111111111"
        );

        assert!(validate_session_path_in(&session_path.to_string_lossy(), &roots).is_ok());
        let state = read_session_state(&session_path).unwrap();
        let msgs = messages_from_state(&state);
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].message_type, "user");
        assert_eq!(msgs[1].message_type, "assistant");
    }

    /// When the same session id exists in both formats, VS Code reads the
    /// `.jsonl` — mirror that priority so the session doesn't list twice.
    #[test]
    fn same_stem_json_and_jsonl_dedups_to_jsonl() {
        let ws_root = tempfile::TempDir::new().unwrap();
        let ws = ws_root.path().join("hash-dual");
        let chat = ws.join("chatSessions");
        fs::create_dir_all(&chat).unwrap();
        fs::write(
            ws.join("workspace.json"),
            r#"{"folder":"file:///Users/me/dual-repo"}"#,
        )
        .unwrap();
        let stem = "dual-1111-1111-1111-111111111111";
        fs::write(
            chat.join(format!("{stem}.json")),
            json!({
                "sessionId": stem,
                "creationDate": 1u64,
                "requests": [{"message": {"text": "OLD json copy"}, "response": []}]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            chat.join(format!("{stem}.jsonl")),
            json!({"kind": 0, "v": {
                "sessionId": stem,
                "creationDate": 2u64,
                "requests": [
                    {"message": {"text": "new jsonl copy"}, "response": []},
                    {"message": {"text": "second"}, "response": []}
                ]
            }})
            .to_string(),
        )
        .unwrap();

        let roots = vec![ws_root.path().to_path_buf()];
        let sessions = load_sessions_in(&ws.to_string_lossy(), &roots).unwrap();
        assert_eq!(sessions.len(), 1, "dual-format session must list once");
        assert_eq!(
            sessions[0].message_count, 2,
            "the .jsonl copy must win over the legacy .json copy"
        );
    }

    /// Multi-root windows record a `workspace` (.code-workspace URI) instead
    /// of `folder` — those workspaces were previously skipped entirely.
    #[test]
    fn multi_root_workspace_key_is_mapped() {
        let ws_root = tempfile::TempDir::new().unwrap();
        let ws = ws_root.path().join("hash-multiroot");
        let chat = ws.join("chatSessions");
        fs::create_dir_all(&chat).unwrap();
        fs::write(
            ws.join("workspace.json"),
            r#"{"workspace":"file:///Users/me/monorepo/all.code-workspace"}"#,
        )
        .unwrap();
        fs::write(
            chat.join("mr-1111-1111-1111-111111111111.jsonl"),
            json!({"kind": 0, "v": {
                "sessionId": "mr-1111-1111-1111-111111111111",
                "creationDate": 1u64,
                "requests": [{"message": {"text": "hello"}, "response": []}]
            }})
            .to_string(),
        )
        .unwrap();

        let projects = scan_projects_in(ws_root.path(), None).unwrap();
        assert_eq!(projects.len(), 1, "multi-root workspace must surface");
        assert_eq!(
            projects[0].actual_path,
            "/Users/me/monorepo/all.code-workspace"
        );
    }

    #[test]
    fn replay_delete_keeps_array_slots_so_later_indices_hold() {
        let log = build_log(
            json!({"sessionId": "abc", "customTitle": "temp", "requests": [
                {"message": {"text": "a"}, "response": []},
                {"message": {"text": "b"}, "response": []}
            ]}),
            &[
                json!({"kind": 3, "k": ["customTitle"]}),
                json!({"kind": 3, "k": ["requests", 0]}),
                // Written against the writer's state, where "b" is still 1.
                json!({"kind": 1, "k": ["requests", 1, "message", "text"], "v": "b2"}),
            ],
        );
        let state = replay_session(&log).unwrap();
        assert!(state.get("customTitle").is_none());
        let requests = state["requests"].as_array().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].is_null());
        assert_eq!(requests[1]["message"]["text"], "b2");

        let msgs = messages_from_state(&state);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].content.as_ref().unwrap()[0]["text"], "b2");
    }

    #[test]
    fn replay_push_with_index_drops_the_replaced_tail() {
        let log = build_log(
            json!({"sessionId": "abc", "requests": [{
                "message": {"text": "q"},
                "response": [{"value": "first try"}, {"value": "stale"}]
            }]}),
            // The response was redone from part 0.
            &[json!({"kind": 2, "k": ["requests", 0, "response"], "i": 0,
                "v": [{"value": "second try"}]})],
        );
        let state = replay_session(&log).unwrap();
        assert_eq!(
            state["requests"][0]["response"],
            json!([{"value": "second try"}])
        );

        // A truncation alone carries no `v`.
        let log = build_log(
            json!({"sessionId": "abc", "requests": [
                {"message": {"text": "kept"}, "response": []},
                {"message": {"text": "removed"}, "response": []}
            ]}),
            &[json!({"kind": 2, "k": ["requests"], "i": 1})],
        );
        let state = replay_session(&log).unwrap();
        assert_eq!(state["requests"].as_array().unwrap().len(), 1);
        assert_eq!(state["requests"][0]["message"]["text"], "kept");
    }

    /// Tool parts as `ChatToolInvocation.toJSON()` writes them.
    fn tool_session() -> Value {
        json!({
            "sessionId": "sess-tools",
            "creationDate": 1700000000000u64,
            "requests": [{
                "requestId": "req-1",
                "message": {"text": "run things"},
                "response": [
                    {"kind": "thinking", "value": ["Plan: ", "count, then fail."]},
                    {"kind": "toolInvocationSerialized", "toolId": "run_in_terminal",
                        "toolCallId": "t-seq", "isComplete": true,
                        "invocationMessage": "Running `seq 1 3`",
                        "pastTenseMessage": "Ran `seq 1 3`",
                        "toolSpecificData": {"kind": "terminal", "language": "sh",
                            "commandLine": {"original": "seq 1 3"},
                            "terminalCommandOutput": {"text": "1\n2\n3", "lineCount": 3},
                            "terminalCommandState": {"exitCode": 0}}},
                    {"kind": "toolInvocationSerialized", "toolId": "run_in_terminal",
                        "toolCallId": "t-fail", "isComplete": true,
                        "invocationMessage": {"value": "Running `exit 3`"},
                        "pastTenseMessage": {"value": "Ran `exit 3`"},
                        "toolSpecificData": {"kind": "terminal", "language": "sh",
                            "commandLine": {"original": "exit 3", "userEdited": "echo boom; exit 3"},
                            "terminalCommandOutput": {"text": "boom"},
                            "terminalCommandState": {"exitCode": 3}}},
                    {"kind": "toolInvocationSerialized", "toolId": "mcp_cchv_echo",
                        "toolCallId": "t-mcp", "isComplete": true,
                        "invocationMessage": {"value": "Running echo"},
                        "pastTenseMessage": {"value": "Ran echo"},
                        "resultDetails": {"input": "{\"text\":\"hi\"}", "output": [
                            {"type": "embed", "isText": true, "value": "echo: hi"},
                            {"type": "embed", "mimeType": "image/png", "value": "iVBORw0K"}
                        ]}},
                    {"kind": "toolInvocationSerialized", "toolId": "mcp_cchv_fail",
                        "toolCallId": "t-mcp-fail", "isComplete": true,
                        "invocationMessage": {"value": "Running fail"},
                        "pastTenseMessage": {"value": "Ran fail"},
                        "resultDetails": {"input": "{}", "isError": true, "output": [
                            {"type": "embed", "isText": true, "value": "it broke"}
                        ]}},
                    {"kind": "toolInvocationSerialized", "toolId": "copilot_findFiles",
                        "toolCallId": "t-find", "isComplete": true,
                        "invocationMessage": {"value": "Searching for `*.rs`"},
                        "pastTenseMessage": {"value": "Searched for `*.rs`, 2 results"},
                        "toolSpecificData": {"kind": "input", "rawInput": {"query": "*.rs"}},
                        "resultDetails": [
                            {"$mid": 1, "scheme": "file", "path": "/repo/a.rs", "fsPath": "/repo/a.rs"},
                            {"uri": {"$mid": 1, "scheme": "file", "path": "/repo/b.rs"},
                                "range": {"startLineNumber": 1}}
                        ]},
                    {"kind": "toolInvocationSerialized", "toolId": "copilot_readFile",
                        "toolCallId": "t-denied", "isComplete": true,
                        "invocationMessage": {"value": "Reading secret"},
                        "pastTenseMessage": {"value": "Read secret"},
                        "resultError": "The user cancelled the tool call."}
                ]
            }]
        })
    }

    #[test]
    fn tools_show_their_commands_arguments_and_real_output() {
        let msgs = messages_from_state(&tool_session());
        let blocks = msgs[1].content.as_ref().unwrap().as_array().unwrap();
        let block = |kind: &str, id: &str| {
            blocks
                .iter()
                .find(|b| b["type"] == kind && (b["id"] == id || b["tool_use_id"] == id))
                .unwrap_or_else(|| panic!("no {kind} for {id}"))
                .clone()
        };

        assert_eq!(blocks[0]["thinking"], "Plan: count, then fail.");

        assert_eq!(
            block("tool_use", "t-seq")["input"],
            json!({"command": "seq 1 3"})
        );
        let seq = block("tool_result", "t-seq");
        assert_eq!(seq["content"], "1\n2\n3");
        assert!(seq.get("is_error").is_none());

        // What the user ran after editing the command, and its failure.
        assert_eq!(
            block("tool_use", "t-fail")["input"],
            json!({"command": "echo boom; exit 3"})
        );
        let fail = block("tool_result", "t-fail");
        assert_eq!(fail["content"], "boom");
        assert_eq!(fail["is_error"], true);

        assert_eq!(block("tool_use", "t-mcp")["input"], json!({"text": "hi"}));
        assert_eq!(
            block("tool_result", "t-mcp")["content"],
            "echo: hi\n[image/png data]"
        );
        let mcp_fail = block("tool_result", "t-mcp-fail");
        assert_eq!(mcp_fail["content"], "it broke");
        assert_eq!(mcp_fail["is_error"], true);

        assert_eq!(
            block("tool_use", "t-find")["input"],
            json!({"query": "*.rs"})
        );
        assert_eq!(
            block("tool_result", "t-find")["content"],
            "Searched for `*.rs`, 2 results\n/repo/a.rs\n/repo/b.rs"
        );

        // No arguments recorded: the sentence stays the input.
        assert_eq!(
            block("tool_use", "t-denied")["input"],
            json!({"message": "Reading secret"})
        );
        let denied = block("tool_result", "t-denied");
        assert_eq!(denied["content"], "The user cancelled the tool call.");
        assert_eq!(denied["is_error"], true);
    }

    #[test]
    fn failures_and_text_inputs_survive_every_result_shape() {
        let part = |extra: Value| {
            let mut p = json!({"kind": "toolInvocationSerialized", "toolId": "t",
                "toolCallId": "c", "isComplete": true});
            p.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            p
        };
        // A failure with no output, error text or past-tense sentence.
        let bare = tool_result(&part(json!({"resultError": true}))).unwrap();
        assert!(bare.is_error);
        // `isError` is read even when another field supplies the text.
        let simple = tool_result(&part(json!({
            "toolSpecificData": {"kind": "simpleToolInvocation", "input": "x", "output": "boom"},
            "resultDetails": {"input": "x", "output": [], "isError": true}
        })))
        .unwrap();
        assert_eq!(simple.text, "boom");
        assert!(simple.is_error);
        // A non-JSON input (`inputLanguage: shellscript`) is kept as text.
        assert_eq!(
            tool_input(&part(json!({"resultDetails":
                {"input": "echo hi", "inputLanguage": "shellscript", "output": []}}))),
            json!({"input": "echo hi"})
        );
    }

    #[test]
    #[serial_test::serial]
    fn renamed_chat_is_titled_by_its_name() {
        let home = crate::test_utils::SandboxHome::new();
        let ws_root = native_user_data(home.path()).join("workspaceStorage");
        write_workspace(&ws_root, "hash-a", "/work/app", "first prompt");
        let chat = ws_root.join("hash-a").join("chatSessions");
        let session = fs::read_dir(&chat).unwrap().next().unwrap().unwrap().path();
        let mut log = fs::read_to_string(&session).unwrap();
        log.push('\n');
        log.push_str(&json!({"kind": 1, "k": ["customTitle"], "v": "Release plan"}).to_string());
        fs::write(&session, log).unwrap();

        let project = scan_projects().unwrap().remove(0);
        let sessions = load_sessions(&project.path, false).unwrap();
        assert_eq!(sessions[0].summary.as_deref(), Some("Release plan"));
        assert!(sessions[0].is_renamed);
    }

    #[test]
    fn replay_push_creates_a_missing_array() {
        let log = build_log(
            json!({"sessionId": "abc", "requests": [{"message": {"text": "q"}}]}),
            &[json!({"kind": 2, "k": ["requests", 0, "response"], "v": [{"value": "a"}]})],
        );
        let state = replay_session(&log).unwrap();
        assert_eq!(state["requests"][0]["response"], json!([{"value": "a"}]));
    }

    #[test]
    fn replay_push_ignores_an_index_beyond_the_bound() {
        let log = build_log(
            json!({"sessionId": "abc", "requests": [{"message": {"text": "q"}, "response": []}]}),
            &[json!({"kind": 2, "k": ["requests"], "i": 4_000_000_000u64, "v": []})],
        );
        let state = replay_session(&log).unwrap();
        assert_eq!(state["requests"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn probe_finds_a_tool_call_after_visible_text() {
        let tmp = tempfile::TempDir::new().unwrap();
        let session_path = tmp.path().join("tool-after-text.jsonl");
        fs::write(
            &session_path,
            json!({"kind": 0, "v": {
                "sessionId": "s",
                "creationDate": 1779490058917u64,
                "requests": [{"message": {"text": "q"}, "response": [
                    {"value": "Let me look."},
                    {"kind": "toolInvocationSerialized", "toolId": "t", "toolCallId": "c"}
                ]}]
            }})
            .to_string(),
        )
        .unwrap();
        let metadata = probe_session_metadata(&session_path).unwrap();
        assert!(metadata.has_tool_use);
        assert_eq!(metadata.message_count, 2);
    }

    /// One request in the shape current Copilot Chat builds write: the
    /// request arrives in the snapshot / an append, and `result` is set by a
    /// later patch once the turn completes.
    fn auto_request_log(result: Value) -> String {
        build_log(
            json!({"sessionId": "sess-usage", "creationDate": 1700000000000u64, "requests": []}),
            &[
                json!({
                    "kind": 2,
                    "k": ["requests"],
                    "v": [{
                        "requestId": "req-1",
                        "responseId": "resp-1",
                        "modelId": "copilot/auto",
                        "timestamp": 1700000005000u64,
                        "message": {"text": "q"},
                        "response": [{"value": "a"}]
                    }]
                }),
                json!({"kind": 1, "k": ["requests", 0, "result"], "v": result}),
            ],
        )
    }

    fn assistant_of(log: &str) -> ClaudeMessage {
        let state = replay_session(log).unwrap();
        messages_from_state(&state)
            .into_iter()
            .find(|m| m.message_type == "assistant")
            .expect("assistant message")
    }

    #[test]
    fn usage_and_model_come_from_patched_result() {
        let msg = assistant_of(&auto_request_log(json!({
            "details": "Claude Haiku 4.5 \u{2022} 1x",
            "usage": {
                "promptTokens": 24262,
                "completionTokens": 370,
                "promptTokenDetails": [{"category": "System", "label": "x", "percentageOfPrompt": 10}]
            },
            "metadata": {"promptTokens": 1, "outputTokens": 2}
        })));
        assert_eq!(msg.model.as_deref(), Some("copilot/claude-haiku-4.5"));
        let usage = msg.usage.expect("usage");
        assert_eq!(usage.input_tokens, Some(24262));
        assert_eq!(usage.output_tokens, Some(370));
        assert_eq!(usage.cache_read_input_tokens, None);
        assert_eq!(usage.cache_creation_input_tokens, None);
    }

    #[test]
    fn usage_falls_back_to_result_metadata() {
        let msg = assistant_of(&auto_request_log(json!({
            "metadata": {"promptTokens": 1000, "outputTokens": 50}
        })));
        let usage = msg.usage.expect("usage");
        assert_eq!(usage.input_tokens, Some(1000));
        assert_eq!(usage.output_tokens, Some(50));
        // No details: Auto stays unresolved.
        assert_eq!(msg.model.as_deref(), Some("copilot/auto"));
    }

    #[test]
    fn usage_prefers_result_over_top_level_completion_tokens() {
        let req = json!({
            "completionTokens": 7,
            "result": {"usage": {"promptTokens": 10, "completionTokens": 20}}
        });
        let usage = extract_request_usage(&req).unwrap();
        assert_eq!(usage.input_tokens, Some(10));
        assert_eq!(usage.output_tokens, Some(20));

        // Legacy rows: output only.
        let legacy = extract_request_usage(&json!({"completionTokens": 7})).unwrap();
        assert_eq!(legacy.input_tokens, None);
        assert_eq!(legacy.output_tokens, Some(7));

        assert!(extract_request_usage(&json!({"result": {}})).is_none());
    }

    #[test]
    fn usage_falls_back_per_count() {
        // `result.usage` has only the output; the input comes from metadata.
        let req = json!({"result": {
            "usage": {"completionTokens": 370},
            "metadata": {"promptTokens": 24262, "outputTokens": 999}
        }});
        let usage = extract_request_usage(&req).unwrap();
        assert_eq!(usage.input_tokens, Some(24262));
        assert_eq!(usage.output_tokens, Some(370));

        // `result.usage` has only the input; the output comes from metadata.
        let req = json!({"result": {
            "usage": {"promptTokens": 100},
            "metadata": {"promptTokens": 1, "outputTokens": 20}
        }});
        let usage = extract_request_usage(&req).unwrap();
        assert_eq!(usage.input_tokens, Some(100));
        assert_eq!(usage.output_tokens, Some(20));

        // Input from `result.usage`, output only at the legacy top level.
        let req = json!({
            "completionTokens": 7,
            "result": {"usage": {"promptTokens": 100}}
        });
        let usage = extract_request_usage(&req).unwrap();
        assert_eq!(usage.input_tokens, Some(100));
        assert_eq!(usage.output_tokens, Some(7));

        // A malformed count in `result.usage` does not block the fallback.
        let req = json!({"result": {
            "usage": {"promptTokens": -1, "completionTokens": 5},
            "metadata": {"promptTokens": 42}
        }});
        let usage = extract_request_usage(&req).unwrap();
        assert_eq!(usage.input_tokens, Some(42));
        assert_eq!(usage.output_tokens, Some(5));
    }

    #[test]
    fn usage_ignores_malformed_counts_and_saturates() {
        let req = json!({
            "result": {"usage": {"promptTokens": -5, "completionTokens": 1.5}},
            "completionTokens": "12"
        });
        // Every count is unusable, so there is no usage at all.
        assert!(extract_request_usage(&req).is_none());

        let huge = json!({"result": {"usage": {"promptTokens": 10_000_000_000u64}}});
        let usage = extract_request_usage(&huge).unwrap();
        assert_eq!(usage.input_tokens, Some(u32::MAX));
        assert_eq!(usage.output_tokens, None);
    }

    #[test]
    fn auto_model_resolves_display_names_to_slugs() {
        for (details, slug) in [
            ("Claude Haiku 4.5 \u{2022} 1x", "copilot/claude-haiku-4.5"),
            ("GPT-5 mini \u{2022} 0x", "copilot/gpt-5-mini"),
            ("Gemini 2.5 Pro \u{2022} 1x", "copilot/gemini-2.5-pro"),
            ("Claude Opus 4.1 \u{2022} 10x", "copilot/claude-opus-4.1"),
            ("GPT-4.1 \u{2022} 0.33x", "copilot/gpt-4.1"),
            ("Claude Haiku 4.5 \u{2022} 1X", "copilot/claude-haiku-4.5"),
            (
                "Claude Sonnet 4.5 (Preview) \u{2022} 1x",
                "copilot/claude-sonnet-4.5",
            ),
        ] {
            let req = json!({"modelId": "copilot/auto", "result": {"details": details}});
            assert_eq!(
                resolve_request_model(&req).as_deref(),
                Some(slug),
                "{details}"
            );
        }
    }

    #[test]
    fn model_falls_back_to_model_id_when_unresolvable() {
        for details in [
            "Claude Haiku 4.5",
            "Claude Haiku 4.5 \u{2022} fast",
            "\u{2022} 1x",
            "Claude Haiku 4.5 \u{2022} x",
            "a \u{2022} b \u{2022} 1x",
            "Auto \u{2022} 1x",
            "AUTO \u{2022} 1x",
            "Auto (Preview) \u{2022} 1x",
        ] {
            let req = json!({"modelId": "copilot/auto", "result": {"details": details}});
            assert_eq!(
                resolve_request_model(&req).as_deref(),
                Some("copilot/auto"),
                "{details}"
            );
        }
        // Explicitly chosen models are never rewritten, even with details.
        let explicit = json!({
            "modelId": "copilot/gpt-5",
            "result": {"details": "Claude Haiku 4.5 \u{2022} 1x"}
        });
        assert_eq!(
            resolve_request_model(&explicit).as_deref(),
            Some("copilot/gpt-5")
        );
        assert!(resolve_request_model(&json!({})).is_none());

        // The "auto" check on `modelId` ignores case.
        for model_id in ["Copilot/Auto", "AUTO", "auto"] {
            let req = json!({
                "modelId": model_id,
                "result": {"details": "GPT-5 mini \u{2022} 0x"}
            });
            assert_eq!(
                resolve_request_model(&req).as_deref(),
                Some("copilot/gpt-5-mini"),
                "{model_id}"
            );
        }
        // Only a whole last segment counts as auto.
        let auto_mini = json!({
            "modelId": "copilot/auto-mini",
            "result": {"details": "GPT-5 mini \u{2022} 0x"}
        });
        assert_eq!(
            resolve_request_model(&auto_mini).as_deref(),
            Some("copilot/auto-mini")
        );
    }
}

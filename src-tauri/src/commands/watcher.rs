use crate::providers;
use crate::utils::{is_safe_storage_id, strip_windows_extended_prefix};
use lru::LruCache;
use notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_mini::{new_debouncer, DebouncedEvent, DebouncedEventKind, Debouncer};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileWatchEvent {
    pub project_path: String,
    pub session_path: String,
    pub event_type: String,
    /// The session's file no longer exists: the list drops its row.
    #[serde(default)]
    pub removed: bool,
}

/// LRU cache for `OpenCode` session-to-project mappings, capped at 10,000 entries.
/// Each entry is ~150 bytes, bounding memory at ~1.5MB regardless of watcher activity.
///
/// Motivation: the file watcher calls `remember_opencode_project_id()` on every
/// `.jsonl` change event (debounced to 500ms). With a plain `HashMap` the cache
/// grew without bound for long-lived sessions — observed at multiple GB after a
/// few days of continuous use. An LRU evicts the least-recently-used keys once
/// capacity is reached, so memory stays flat.
type OpenCodeSessionCache = LruCache<String, String>;

static OPENCODE_SESSION_PROJECT_CACHE: std::sync::OnceLock<Mutex<OpenCodeSessionCache>> =
    std::sync::OnceLock::new();

/// Build the bounded `OpenCode` session-project cache (10,000-entry LRU).
fn create_opencode_cache() -> Mutex<OpenCodeSessionCache> {
    // 10,000 entries × ~150 bytes/entry ≈ 1.5MB peak.
    let capacity = NonZeroUsize::new(10_000).expect("10,000 is non-zero");
    Mutex::new(LruCache::new(capacity))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileSignature {
    len: u64,
    modified_unix_nanos: u64,
}

static WATCHED_FILE_SIGNATURES: OnceLock<Mutex<HashMap<PathBuf, FileSignature>>> = OnceLock::new();

/// The desktop app's one file watcher; the frontend's `useFileWatcher` listens
/// for the `session-file-changed` events it emits.
///
/// Started at launch (`sync_desktop_watcher` in `setup`), brought up to date
/// when the main Claude folder, the custom Claude directories or the live
/// refresh setting change, stopped on exit. Live refresh off (`settings.liveRefresh: false`, #820)
/// runs no watcher. The `WebUI` server runs its own watcher
/// (`start_server_file_watcher` in `lib.rs`).
#[derive(Default)]
pub struct WatcherState(Mutex<Option<ActiveWatcher>>);

/// A running watcher and the roots it was registered on.
struct ActiveWatcher {
    roots: Vec<PathBuf>,
    /// Kept alive for the watcher to run; dropping it stops the watcher.
    _debouncer: Debouncer<RecommendedWatcher>,
}

/// What `WatcherState::sync` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatcherSync {
    /// A watcher now runs on this many roots.
    Started(usize),
    /// The watcher already ran on the same roots and was kept.
    Running,
    /// No root could be watched; no watcher runs.
    Disabled,
    /// Live refresh is turned off; no watcher runs.
    Off,
}

impl WatcherState {
    /// Run one watcher over the roots `collect_roots` returns, calling
    /// `on_event` for each debounced event; `None` (live refresh off) stops
    /// the watcher. Idempotent: the running watcher is kept when its roots are
    /// the same; otherwise it is replaced. `collect_roots` runs under the lock,
    /// so concurrent syncs apply the setting and roots each one read in order.
    fn sync<F>(
        &self,
        collect_roots: impl FnOnce() -> Option<Vec<PathBuf>>,
        on_event: F,
    ) -> WatcherSync
    where
        F: Fn(&DebouncedEvent) + Send + 'static,
    {
        let mut slot = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(roots) = collect_roots() else {
            *slot = None;
            return WatcherSync::Off;
        };
        if slot.as_ref().is_some_and(|active| active.roots == roots) {
            return WatcherSync::Running;
        }
        // Stop the old watcher before registering the new one.
        *slot = None;
        match watch_roots(roots, on_event) {
            Some((debouncer, roots)) => {
                let watched = roots.len();
                *slot = Some(ActiveWatcher {
                    roots,
                    _debouncer: debouncer,
                });
                WatcherSync::Started(watched)
            }
            None => WatcherSync::Disabled,
        }
    }

    /// Stop the watcher; `false` when none was running.
    pub(crate) fn stop(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .is_some()
    }

    /// Stop the watcher on exit without waiting: a sync holds the lock while it
    /// asks the file system about the roots, and a drive that does not answer
    /// would keep the app from closing. The process ends the watcher anyway.
    pub(crate) fn stop_on_exit(&self) {
        if let Ok(mut slot) = self.0.try_lock() {
            slot.take();
        }
    }
}

/// Create a debounced watcher on every root that can be registered, with
/// the roots registered successfully; `None` when there is none.
fn watch_roots<F>(
    roots: Vec<PathBuf>,
    on_event: F,
) -> Option<(Debouncer<RecommendedWatcher>, Vec<PathBuf>)>
where
    F: Fn(&DebouncedEvent) + Send + 'static,
{
    if roots.is_empty() {
        log::warn!("No history directory found; real-time file watcher disabled");
        return None;
    }
    let mut debouncer = new_debouncer(
        Duration::from_millis(500),
        move |result: Result<Vec<DebouncedEvent>, notify::Error>| match result {
            Ok(events) => events.iter().for_each(&on_event),
            Err(error) => log::error!("File watcher error: {error:?}"),
        },
    )
    .map_err(|error| log::error!("Failed to create file watcher: {error}"))
    .ok()?;

    let mut watched = roots;
    watched.retain(
        |root| match debouncer.watcher().watch(root, RecursiveMode::Recursive) {
            Ok(()) => {
                log::info!("File watcher active: {}", root.display());
                true
            }
            Err(error) => {
                log::warn!("Failed to watch {}: {error}", root.display());
                false
            }
        },
    );
    if watched.is_empty() {
        log::warn!("Real-time updates disabled (no watch path could be registered)");
        return None;
    }
    Some((debouncer, watched))
}

/// Start the desktop watcher over `collect_watch_paths`, or bring it up to
/// date with them; stop it when live refresh is off. Blocking (file system).
///
/// The watched trees are not walked to prime signatures: a history of tens of
/// thousands of files would be read at every launch. `is_change_since`
/// decides a file's first event from its own timestamps instead.
pub fn sync_desktop_watcher(app_handle: &AppHandle) -> WatcherSync {
    let handle = app_handle.clone();
    let started = SystemTime::now();
    app_handle.state::<WatcherState>().sync(
        || {
            let live_refresh = super::metadata::get_user_data_path()
                .map_or(true, |path| super::metadata::live_refresh_enabled_in(&path));
            live_refresh.then(|| collect_watch_paths(saved_claude_folder(app_handle).as_deref()))
        },
        move |event| handle_file_event(&handle, event, started),
    )
}

/// Run [`sync_desktop_watcher`] off the async runtime.
pub(crate) async fn sync_desktop_watcher_async(
    app_handle: AppHandle,
) -> Result<WatcherSync, String> {
    tauri::async_runtime::spawn_blocking(move || sync_desktop_watcher(&app_handle))
        .await
        .map_err(|e| format!("Task join error: {e}"))
}

/// Ensure the desktop watcher runs. Idempotent: the app starts it at launch, so
/// this normally answers `watcher-running`.
#[tauri::command]
pub async fn start_file_watcher(app_handle: AppHandle) -> Result<String, String> {
    match sync_desktop_watcher_async(app_handle).await? {
        WatcherSync::Started(_) => Ok("watcher-started".to_string()),
        WatcherSync::Running => Ok("watcher-running".to_string()),
        WatcherSync::Disabled => Err("No history directory could be watched".to_string()),
        WatcherSync::Off => Err("Live refresh is turned off".to_string()),
    }
}

/// Stop the desktop watcher.
#[tauri::command]
pub async fn stop_file_watcher(app_handle: AppHandle) -> Result<(), String> {
    if app_handle.state::<WatcherState>().stop() {
        log::info!("File watcher stopped");
        Ok(())
    } else {
        Err("No active file watcher found".to_string())
    }
}

/// The main Claude folder the desktop app saved (`setClaudePath` in the
/// frontend, through the store plugin); `None` while it is `~/.claude`.
fn saved_claude_folder(app_handle: &AppHandle) -> Option<PathBuf> {
    let settings = tauri_plugin_store::resolve_store_path(app_handle, "settings.json").ok()?;
    saved_claude_folder_in(&settings)
}

fn saved_claude_folder_in(settings: &Path) -> Option<PathBuf> {
    let content = std::fs::read_to_string(settings).ok()?;
    let settings: serde_json::Value = serde_json::from_str(&content).ok()?;
    let folder = settings.get("claudePath")?.as_str()?;
    (!folder.is_empty()).then(|| PathBuf::from(folder))
}

/// The Claude roots under `home`: the `projects/` of the main folder
/// (`main_folder`, or `~/.claude`), of each valid custom Claude directory in
/// `user-data.json`, and of `~/.claude`.
///
/// Each is spelled as the listing spells it (`scan_projects` joins `projects`
/// to the folder as it was entered). Event paths are joined onto the watched
/// root, and the frontend compares them with the listed ones by strict
/// equality. A folder entered twice is watched once, as the main folder first.
fn claude_watch_roots(home: &Path, main_folder: Option<&Path>) -> Vec<PathBuf> {
    // Dropped before any check, which would already reach over the network
    // (and start a stopped WSL distro).
    let is_local = |dir: &Path| !(cfg!(windows) && is_network_path(&dir.to_string_lossy()));

    let default_folder = home.join(".claude");
    let user_data = home.join(".claude-history-viewer").join("user-data.json");
    let custom = super::metadata::custom_claude_dirs_in(&user_data)
        .into_iter()
        .map(PathBuf::from)
        .filter(|dir| is_local(dir) && crate::utils::validate_custom_claude_path(dir).is_ok());

    let mut seen = std::collections::HashSet::new();
    std::iter::once(main_folder.unwrap_or(&default_folder).to_path_buf())
        .filter(|dir| is_local(dir))
        .chain(custom)
        .chain(std::iter::once(default_folder.clone()))
        .map(|dir| dir.join("projects"))
        .filter(|root| root.is_dir())
        .filter(|root| seen.insert(root.canonicalize().unwrap_or_else(|_| root.clone())))
        .collect()
}

/// Collect available provider directories to watch for live session file
/// updates: the desktop watcher and the `WebUI` server watcher use the same.
///
/// Network locations are left out (#819): they would be watched over the
/// network, and change notifications from them are not reliable. Their sessions
/// are still read; the periodic refresh covers them.
///
/// `main_claude_folder` is the desktop app's saved one (`claude_watch_roots`).
pub(crate) fn collect_watch_paths(main_claude_folder: Option<&Path>) -> Vec<PathBuf> {
    use std::collections::HashSet;

    let mut paths: Vec<PathBuf> = crate::utils::home_dir()
        .map(|home| claude_watch_roots(&home, main_claude_folder))
        .unwrap_or_default();

    if let Some(codex_base) = providers::codex::get_base_path() {
        let base = PathBuf::from(codex_base);
        let sessions = base.join("sessions");
        let archived_sessions = base.join("archived_sessions");
        if sessions.is_dir() {
            paths.push(sessions);
        }
        if archived_sessions.is_dir() {
            paths.push(archived_sessions);
        }
    }

    if let Some(kimi_base) = providers::kimi::get_base_path() {
        let sessions = PathBuf::from(kimi_base).join("sessions");
        if sessions.is_dir() {
            paths.push(sessions);
        }
    }

    // Kimi Code (the `~/.kimi-code` rewrite) sessions. Symlinked sessions
    // roots are not registered — `is_dir()` follows symlinks, and watching
    // through one would observe directories outside the store.
    if let Some(kimi_code_root) = providers::kimi_code::default_root() {
        let sessions = kimi_code_root.join("sessions");
        let is_real_dir = std::fs::symlink_metadata(&sessions)
            .map(|meta| meta.file_type().is_dir())
            .unwrap_or(false);
        if is_real_dir {
            paths.push(sessions);
        }
    }

    // Pi / oh-my-pi: get_base_path() is already the sessions root.
    if let Some(pi_base) = providers::pi::get_base_path() {
        let sessions = PathBuf::from(pi_base);
        if sessions.is_dir() {
            paths.push(sessions);
        }
    }

    if let Some(ompi_base) = providers::ompi::get_base_path() {
        let sessions = PathBuf::from(ompi_base);
        if sessions.is_dir() {
            paths.push(sessions);
        }
    }

    if let Some(opencode_base) = providers::opencode::get_base_path() {
        let base = PathBuf::from(&opencode_base);
        let storage = base.join("storage");
        let session = storage.join("session");
        let message = storage.join("message");
        if session.is_dir() {
            paths.push(session);
        }
        if message.is_dir() {
            paths.push(message);
        }
        // Watch opencode.db for SQLite-based storage changes
        let db_path = base.join("opencode.db");
        if db_path.is_file() {
            paths.push(base);
        }
    }

    // Kilo Code keeps its OpenCode-core sessions in kilo.db (no file-backed
    // session/message storage dirs), so watching the store root covers it.
    // Symlinked roots/databases are not registered — `is_file()` follows
    // symlinks, and watching through one would observe paths outside the
    // store (same hardening as the Kimi Code block above).
    if let Some(kilo_base) = providers::kilo::get_base_path() {
        let base = PathBuf::from(&kilo_base);
        let is_real = |path: &Path, check: fn(&std::fs::FileType) -> bool| {
            std::fs::symlink_metadata(path)
                .map(|meta| check(&meta.file_type()))
                .unwrap_or(false)
        };
        if is_real(&base, std::fs::FileType::is_dir)
            && is_real(
                &base.join(providers::kilo::DB_FILE),
                std::fs::FileType::is_file,
            )
        {
            paths.push(base);
        }
    }

    if let Some(codebuddy_base) = providers::codebuddy::get_base_path() {
        let codebuddy_projects = PathBuf::from(codebuddy_base);
        if codebuddy_projects.is_dir() {
            paths.push(codebuddy_projects);
        }
    }

    if let Some(cursor_agent_base) = providers::cursor_agent::get_base_path() {
        let cursor_agent_projects = PathBuf::from(cursor_agent_base);
        if cursor_agent_projects.is_dir() {
            paths.push(cursor_agent_projects);
        }
    }

    if let Some(continue_base) = providers::continue_dev::get_base_path() {
        let continue_sessions = PathBuf::from(continue_base);
        if continue_sessions.is_dir() {
            paths.push(continue_sessions);
        }
    }

    if let Some(pearai_base) = providers::pearai::get_base_path() {
        let pearai_sessions = PathBuf::from(pearai_base);
        if pearai_sessions.is_dir() {
            paths.push(pearai_sessions);
        }
    }

    if let Some(goose_base) = providers::goose::get_base_path() {
        let goose_sessions = PathBuf::from(goose_base);
        if goose_sessions.is_dir() {
            paths.push(goose_sessions);
        }
    }

    if let Some(llm_base) = providers::llm::get_base_path() {
        let llm_dir = PathBuf::from(llm_base);
        if llm_dir.is_dir() {
            paths.push(llm_dir);
        }
    }

    if let Some(amazon_q_base) = providers::amazon_q::get_base_path() {
        let amazon_q_dir = PathBuf::from(amazon_q_base);
        if amazon_q_dir.is_dir() {
            paths.push(amazon_q_dir);
        }
    }

    if let Some(oi_base) = providers::openinterpreter::get_base_path() {
        for sub in ["sessions", "archived_sessions"] {
            let dir = PathBuf::from(&oi_base).join(sub);
            if dir.is_dir() {
                paths.push(dir);
            }
        }
    }

    if let Some(qwen_base) = providers::qwen::get_base_path() {
        let qwen_projects = PathBuf::from(qwen_base);
        if qwen_projects.is_dir() {
            paths.push(qwen_projects);
        }
    }

    if let Some(zcode_base) = providers::zcode::get_base_path() {
        let zcode_dir = PathBuf::from(zcode_base);
        if zcode_dir.is_dir() {
            paths.push(zcode_dir);
        }
    }

    if let Some(zed_base) = providers::zed::get_base_path() {
        let zed_dir = PathBuf::from(zed_base);
        if zed_dir.is_dir() {
            paths.push(zed_dir);
        }
    }

    if let Some(oh_base) = providers::openhands::get_base_path() {
        let oh_dir = PathBuf::from(oh_base);
        if oh_dir.is_dir() {
            paths.push(oh_dir);
        }
    }

    if let Some(trae_base) = providers::trae::get_base_path() {
        let trae_dir = PathBuf::from(trae_base);
        if trae_dir.is_dir() {
            paths.push(trae_dir);
        }
    }

    if let Some(vibe_base) = providers::vibe::get_base_path() {
        let vibe_sessions = PathBuf::from(vibe_base).join("logs/session");
        if vibe_sessions.is_dir() {
            paths.push(vibe_sessions);
        }
    }

    if let Some(copilot_base) = providers::copilot_cli::get_base_path() {
        let session_state = PathBuf::from(copilot_base).join("session-state");
        if session_state.is_dir() {
            paths.push(session_state);
        }
    }

    // VS Code `workspaceStorage` is not watched: no extractor maps a Copilot
    // Chat file to an event, and the folder holds every extension's caches
    // (cpptools' IntelliSense database alone can be gigabytes) (#819).

    let mut seen = HashSet::new();
    paths
        .into_iter()
        .filter(|p| seen.insert(p.clone()))
        .filter(|p| {
            let network = is_on_network(p);
            if network {
                log::info!("Not watching network path {}", p.display());
            }
            !network
        })
        .collect::<Vec<_>>()
}

/// Whether a watch root is on the network, including through a mapped drive or
/// a link (canonicalizing resolves both to the UNC form).
fn is_on_network(root: &Path) -> bool {
    cfg!(windows)
        && (is_network_path(&root.to_string_lossy())
            || root
                .canonicalize()
                .is_ok_and(|real| is_network_path(&real.to_string_lossy())))
}

/// A Windows network path: UNC (`\\server\share`, `\\wsl.localhost\…`,
/// `\\wsl$\…`) or its extended form `\\?\UNC\…`. Local extended paths
/// (`\\?\C:\…`) and device paths (`\\.\…`) are not.
fn is_network_path(path: &str) -> bool {
    path.starts_with(r"\\?\UNC\")
        || (path.starts_with(r"\\") && !path.starts_with(r"\\?\") && !path.starts_with(r"\\.\"))
}

/// Convert a debounced filesystem event into a [`FileWatchEvent`] if applicable.
///
/// Returns `None` for non-`.jsonl` files or if project/session paths cannot be
/// extracted. Used by the `WebUI` SSE server watcher, which primes the
/// signatures of its roots ([`prime_watch_signatures`]).
pub fn to_file_watch_event(event: &DebouncedEvent) -> Option<FileWatchEvent> {
    file_watch_event_since(event, None)
}

/// [`to_file_watch_event`] for a watcher whose roots were not primed: with
/// `started`, the first event of a file counts as a change only when the file
/// was written since then.
fn file_watch_event_since(
    event: &DebouncedEvent,
    started: Option<SystemTime>,
) -> Option<FileWatchEvent> {
    // Event paths are joined onto the watched root, and a provider's root can
    // be canonicalized, which on Windows carries the `\\?\` prefix. Every other path the frontend holds (session `file_path`,
    // project `path`) comes without it, so its strict equality checks never
    // matched and live refresh silently did nothing on Windows.
    //
    // Strip it from the input so extractors compare like with like, and again
    // from the output because some extractors (e.g. Pi) canonicalize
    // internally and would bring it back.
    let path = strip_windows_extended_prefix(&event.path);
    let path = path.as_path();
    let (project_path, session_path) = extract_provider_paths(path)?;
    let project_path = strip_extended_prefix_str(project_path);
    let session_path = strip_extended_prefix_str(session_path);

    if !record_content_signature_change(path, started) {
        return None;
    }

    // Note: `notify_debouncer_mini` only provides `Any` / `AnyContinuous` kinds,
    // so content-change filtering is handled with the file signature cache above.
    let event_type = match event.kind {
        DebouncedEventKind::Any | DebouncedEventKind::AnyContinuous | _ => "session-file-changed",
    };

    // Only where the file is the session. For a session that is a folder or a
    // database entry, a deleted file does not mean the session is gone.
    let removed = Path::new(&session_path) == path
        && std::fs::symlink_metadata(path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);

    Some(FileWatchEvent {
        project_path,
        session_path,
        event_type: event_type.to_string(),
        removed,
    })
}

fn strip_extended_prefix_str(path: String) -> String {
    strip_windows_extended_prefix(Path::new(&path))
        .to_string_lossy()
        .into_owned()
}

/// Seed the file signature cache for a watched tree.
///
/// `notify_debouncer_mini` intentionally collapses raw filesystem events into
/// ambiguous `Any` events. On Linux, simply reading a `.jsonl` can surface as an
/// access event; without a content signature check, `WebUI` reloads the selected
/// session, which reads the file again and creates a refresh loop.
pub fn prime_watch_signatures(root: &Path) {
    let Some(mut signatures) = watched_file_signatures().lock().ok() else {
        return;
    };

    for entry in walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        let path = entry.path();
        if extract_provider_paths(path).is_none() {
            continue;
        }
        if let Some(signature) = file_signature(path) {
            signatures.insert(file_signature_key(path), signature);
        }
    }
}

fn watched_file_signatures() -> &'static Mutex<HashMap<PathBuf, FileSignature>> {
    WATCHED_FILE_SIGNATURES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn record_content_signature_change(path: &Path, started: Option<SystemTime>) -> bool {
    let signature = file_signature(path);
    let signature_key = file_signature_key(path);
    let Ok(mut signatures) = watched_file_signatures().lock() else {
        return true;
    };

    if let Some(current) = signature {
        match signatures.get(&signature_key) {
            Some(previous) if *previous == current => false,
            previous => {
                let changed =
                    previous.is_some() || started.map_or(true, |at| is_change_since(path, at));
                signatures.insert(signature_key, current);
                changed
            }
        }
    } else {
        signatures.remove(&signature_key);
        true
    }
}

/// Whether `path` was written or created since `started`. An event for an older
/// file is an access or attribute event (Linux reports a plain read).
///
/// Some file systems store timestamps up to 2 seconds coarse, so that much is
/// allowed: at worst one needless refresh, never a missed write.
fn is_change_since(path: &Path, started: SystemTime) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return true;
    };
    let since = started - Duration::from_secs(2);
    // `created` covers a file copied in with its old modification time.
    [metadata.modified(), metadata.created()]
        .into_iter()
        .flatten()
        .any(|time| time >= since)
}

fn file_signature_key(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn file_signature(path: &Path) -> Option<FileSignature> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }

    let modified = metadata.modified().ok()?;
    let modified_duration = modified.duration_since(UNIX_EPOCH).ok()?;
    let modified_unix_nanos = modified_duration
        .as_secs()
        .saturating_mul(1_000_000_000)
        .saturating_add(u64::from(modified_duration.subsec_nanos()));

    Some(FileSignature {
        len: metadata.len(),
        modified_unix_nanos,
    })
}

/// Extract provider-specific project/session identifiers from changed file path.
fn extract_provider_paths(path: &Path) -> Option<(String, String)> {
    let ext = path.extension()?.to_str()?;
    match ext {
        // Claude + Codex rollout logs
        "jsonl" => {
            if let Some(paths) = extract_vibe_paths(path) {
                return Some(paths);
            }
            if let Some(paths) = extract_kimi_paths(path) {
                return Some(paths);
            }
            if let Some(paths) = extract_kimi_code_paths(path) {
                return Some(paths);
            }
            if let Some(paths) = extract_pi_family_paths(path) {
                return Some(paths);
            }
            if let Some(paths) = extract_copilot_paths(path) {
                return Some(paths);
            }
            if let Some((project_path, session_path)) = extract_paths(path) {
                return Some((
                    project_path.to_string_lossy().to_string(),
                    session_path.to_string_lossy().to_string(),
                ));
            }
            extract_codex_paths(path)
        }
        // Kimi state files and OpenCode storage files
        "json" => extract_vibe_paths(path)
            .or_else(|| extract_kimi_paths(path))
            .or_else(|| extract_kimi_code_paths(path))
            .or_else(|| extract_opencode_paths(path)),
        // OpenCode-core SQLite database change (opencode.db / kilo.db) — emit a
        // broad refresh for every project in that store
        "db" | "db-wal" => extract_opencode_db_event(path),
        _ => None,
    }
}

fn handle_file_event(app_handle: &AppHandle, event: &DebouncedEvent, started: SystemTime) {
    let Some(watch_event) = file_watch_event_since(event, Some(started)) else {
        return;
    };

    // No search-cache invalidation here: the search cache validates each
    // file's (size, mtime) at serve time, so results built from unchanged
    // files stay valid while one session file is being appended to.

    if let Err(e) = app_handle.emit(&watch_event.event_type, &watch_event) {
        log::error!("Failed to emit file watch event: {e}");
    }
}

/// Extract project path and session path from a `.jsonl` file path
///
/// Expected format: `~/.claude/projects/{project_name}/{session_file}.jsonl`
fn extract_paths(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let components: Vec<_> = path.components().collect();
    let len = components.len();

    // Need at least: [..., "projects", "project_name", "file.jsonl"]
    if len < 3 {
        return None;
    }

    // Find the "projects" component
    let projects_idx = components
        .iter()
        .position(|c| c.as_os_str() == "projects")?;

    // Ensure we have at least project_name and filename after "projects"
    if projects_idx + 2 >= len {
        return None;
    }

    // Project path: everything up to and including project_name. Taken from the
    // path itself, which keeps the separators the folder was entered with.
    let project_path = path
        .ancestors()
        .nth(len - (projects_idx + 2))?
        .to_path_buf();

    // Session path is the full path
    let session_path = path.to_path_buf();

    Some((project_path, session_path))
}

/// Extract Codex session identifier from rollout log files.
///
/// Codex rollout files are watched from `~/.codex/sessions` and
/// `~/.codex/archived_sessions`. We always emit a stable pseudo-project key so
/// the frontend can at least refresh active sessions by `session_path`.
fn extract_codex_paths(path: &Path) -> Option<(String, String)> {
    let filename = path.file_name()?.to_string_lossy();
    if !filename.starts_with("rollout-") {
        return None;
    }

    let components: Vec<_> = path.components().collect();
    let has_codex_root = components.iter().any(|c| {
        let s = c.as_os_str();
        s == "sessions" || s == "archived_sessions"
    });
    if !has_codex_root {
        return None;
    }

    Some((
        "codex://watch".to_string(),
        path.to_string_lossy().to_string(),
    ))
}

/// Extract the Copilot session (CLI and desktop) from its event log,
/// `<copilot home>/session-state/<session id>/events.jsonl`.
///
/// The project is grouped by the `cwd` recorded inside the log, so like Codex
/// this emits a pseudo-project key: the frontend knows the project of the open
/// session, and the log need not be read on every write.
fn extract_copilot_paths(path: &Path) -> Option<(String, String)> {
    let session_state = path.parent()?.parent()?;
    (path.ends_with("events.jsonl") && session_state.ends_with("session-state")).then(|| {
        (
            "copilot-cli://watch".to_string(),
            path.to_string_lossy().to_string(),
        )
    })
}

/// Extract Mistral Vibe session identifiers from files under
/// `~/.vibe/logs/session/{session_dir}/`.
fn extract_vibe_paths(path: &Path) -> Option<(String, String)> {
    let filename = path.file_name()?.to_str()?;
    if !matches!(filename, "messages.jsonl" | "meta.json") {
        return None;
    }

    let sessions_root = crate::providers::vibe::get_base_path()
        .map(PathBuf::from)
        .map(|base| base.join("logs/session"))?;
    let canonical_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let session_dir = canonical_path.parent()?;
    let relative = session_dir
        .strip_prefix(
            sessions_root
                .canonicalize()
                .unwrap_or(sessions_root.clone()),
        )
        .ok()?;

    if relative.components().count() != 1 {
        return None;
    }

    let metadata_path = session_dir.join("meta.json");
    if std::fs::symlink_metadata(&metadata_path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return None;
    }
    let cwd = std::fs::read_to_string(&metadata_path)
        .ok()
        .and_then(|content| serde_json::from_str::<serde_json::Value>(&content).ok())
        .and_then(|metadata| {
            metadata
                .get("environment")
                .and_then(|env| env.get("working_directory"))
                .and_then(|cwd| cwd.as_str())
                .map(ToOwned::to_owned)
        })?;

    Some((
        format!("vibe://{cwd}"),
        session_dir.to_string_lossy().to_string(),
    ))
}

/// Extract Pi / oh-my-pi session identifiers from `.jsonl` files under
/// `~/.pi/agent/sessions/<project_dir>/` (and the `~/.omp` twin).
///
/// The project identifier is the store project directory path itself,
/// matching the `ClaudeProject.path` that `providers::pi::scan_store`
/// reports (Pi projects carry no URI scheme).
fn extract_pi_family_paths(path: &Path) -> Option<(String, String)> {
    let roots = [
        crate::providers::pi::get_base_path(),
        crate::providers::ompi::get_base_path(),
    ];
    for root in roots.into_iter().flatten() {
        if let Some(paths) = extract_pi_store_paths(Path::new(&root), path) {
            return Some(paths);
        }
    }
    None
}

/// [`extract_pi_family_paths`] parameterized by the sessions root, so tests
/// can point it at a fixture store.
fn extract_pi_store_paths(sessions_root: &Path, path: &Path) -> Option<(String, String)> {
    // The store root must exist to canonicalize; a missing store can't
    // produce events anyway.
    let canonical_root = sessions_root.canonicalize().ok()?;
    let canonical_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let relative = canonical_path.strip_prefix(&canonical_root).ok()?;

    // Exactly `<project_dir>/<session>.jsonl` — deeper or shallower paths
    // are not Pi session transcripts.
    if relative.components().count() != 2 {
        return None;
    }

    let project_dir = canonical_path.parent()?;
    if std::fs::symlink_metadata(project_dir)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return None;
    }

    Some((
        project_dir.to_string_lossy().to_string(),
        canonical_path.to_string_lossy().to_string(),
    ))
}

/// Extract Kimi session identifiers from files under
/// `~/.kimi/sessions/{project_hash}/{session_id}/`.
fn extract_kimi_paths(path: &Path) -> Option<(String, String)> {
    let filename = path.file_name()?.to_str()?;
    if !matches!(filename, "context.jsonl" | "wire.jsonl" | "state.json") {
        return None;
    }

    let sessions_root = crate::providers::kimi::get_base_path()
        .map(PathBuf::from)
        .map(|base| base.join("sessions"))?;
    // `get_base_path()` canonicalizes, but the watcher event path may not be
    // (e.g. on macOS `/var` is a symlink to `/private/var`), so a raw
    // `strip_prefix` would miss and the Kimi change event would be silently
    // dropped — breaking watcher auto-refresh on macOS. Canonicalize the event
    // path so both sides are like-for-like; fall back to the original path if it
    // no longer exists (e.g. a delete event).
    let canonical_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let relative = canonical_path.strip_prefix(&sessions_root).ok()?;
    let parts: Vec<_> = relative.components().collect();
    if parts.len() != 3 {
        return None;
    }

    let project_path = sessions_root.join(parts[0].as_os_str());
    let session_path = project_path.join(parts[1].as_os_str());

    Some((
        format!("kimi://{}", project_path.to_string_lossy()),
        session_path.to_string_lossy().to_string(),
    ))
}

/// Extract Kimi Code session identifiers from files under
/// `~/.kimi-code/sessions/{wd_workspace}/{session_id}/` — either the session
/// `state.json` (3 path components) or an agent `wire.jsonl` journal
/// (`agents/<id>/wire.jsonl`, 5 components).
fn extract_kimi_code_paths(path: &Path) -> Option<(String, String)> {
    let filename = path.file_name()?.to_str()?;
    if !matches!(filename, "wire.jsonl" | "state.json") {
        return None;
    }

    let sessions_root =
        crate::providers::kimi_code::default_root().map(|base| base.join("sessions"))?;
    // Same canonicalization rationale as `extract_kimi_paths`.
    let canonical_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let relative = canonical_path.strip_prefix(&sessions_root).ok()?;
    let parts: Vec<_> = relative.components().collect();
    let valid_depth = match filename {
        "state.json" => parts.len() == 3,
        _ => parts.len() == 5 && parts[2].as_os_str() == "agents",
    };
    if !valid_depth {
        return None;
    }

    let project_path = sessions_root.join(parts[0].as_os_str());
    let session_path = project_path.join(parts[1].as_os_str());

    Some((
        format!(
            "{}{}",
            crate::providers::kimi_code::SCHEME,
            project_path.to_string_lossy()
        ),
        session_path.to_string_lossy().to_string(),
    ))
}

/// Handle `OpenCode`-core `SQLite` database file changes.
///
/// Covers `opencode.db` and Kilo Code's `kilo.db` (plus their `-wal`
/// companions). Since we cannot determine which project/session changed from
/// a DB write, emit a broad event with `"<scheme>://*"` so the frontend
/// refreshes all data for that store (`opencode://*` or `kilo://*`).
fn extract_opencode_db_event(path: &Path) -> Option<(String, String)> {
    let filename = path.file_name()?.to_str()?;
    let scheme = if filename.starts_with("opencode.") {
        "opencode"
    } else if filename.starts_with("kilo.") {
        "kilo"
    } else {
        return None;
    };
    let wildcard = format!("{scheme}://*");
    Some((wildcard.clone(), wildcard))
}

/// Extract `OpenCode` virtual identifiers from storage JSON files.
///
/// Supported paths:
/// - `<base>/storage/session/<project_id>/<session_id>.json`
/// - `<base>/storage/message/<session_id>/*.json`
fn extract_opencode_paths(path: &Path) -> Option<(String, String)> {
    let components: Vec<_> = path.components().collect();
    let storage_idx = components.iter().position(|c| c.as_os_str() == "storage")?;
    let kind = components.get(storage_idx + 1)?.as_os_str().to_str()?;

    match kind {
        "session" => {
            let storage_root = components_to_path(&components[..=storage_idx]);
            let project_id = components
                .get(storage_idx + 2)?
                .as_os_str()
                .to_string_lossy()
                .to_string();
            if !is_safe_storage_id(&project_id) {
                return None;
            }

            let session_id = path.file_stem()?.to_string_lossy().to_string();
            if !is_safe_storage_id(&session_id) {
                return None;
            }

            remember_opencode_project_id(&storage_root, &session_id, &project_id);
            Some((
                format!("opencode://{project_id}"),
                format!("opencode://{project_id}/{session_id}"),
            ))
        }
        "message" => {
            let session_id = components
                .get(storage_idx + 2)?
                .as_os_str()
                .to_string_lossy()
                .to_string();
            if !is_safe_storage_id(&session_id) {
                return None;
            }

            let storage_root = components_to_path(&components[..=storage_idx]);
            let project_id = find_opencode_project_id(&storage_root, &session_id)?;
            Some((
                format!("opencode://{project_id}"),
                format!("opencode://{project_id}/{session_id}"),
            ))
        }
        _ => None,
    }
}

/// Resolve `OpenCode` `project_id` for a given `session_id` by scanning session manifests.
fn find_opencode_project_id(storage_root: &Path, session_id: &str) -> Option<String> {
    if let Some(cached) = get_cached_opencode_project_id(storage_root, session_id) {
        return Some(cached);
    }

    let session_root = storage_root.join("session");
    let entries = std::fs::read_dir(session_root).ok()?;

    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }

        let project_id = entry.file_name().to_string_lossy().to_string();
        if !is_safe_storage_id(&project_id) {
            continue;
        }

        let manifest = entry.path().join(format!("{session_id}.json"));
        if manifest.is_file() {
            remember_opencode_project_id(storage_root, session_id, &project_id);
            return Some(project_id);
        }
    }

    None
}

fn components_to_path(components: &[std::path::Component<'_>]) -> PathBuf {
    let mut p = PathBuf::new();
    for component in components {
        p.push(component.as_os_str());
    }
    p
}

fn opencode_cache_key(storage_root: &Path, session_id: &str) -> String {
    format!("{}::{session_id}", storage_root.to_string_lossy())
}

fn get_cached_opencode_project_id(storage_root: &Path, session_id: &str) -> Option<String> {
    let cache = OPENCODE_SESSION_PROJECT_CACHE.get_or_init(create_opencode_cache);
    let key = opencode_cache_key(storage_root, session_id);
    // LRU `get` needs `&mut` because a hit refreshes recency ordering.
    let mut guard = cache.lock().ok()?;
    guard.get(&key).cloned()
}

fn remember_opencode_project_id(storage_root: &Path, session_id: &str, project_id: &str) {
    let cache = OPENCODE_SESSION_PROJECT_CACHE.get_or_init(create_opencode_cache);
    let key = opencode_cache_key(storage_root, session_id);
    if let Ok(mut guard) = cache.lock() {
        // `put` evicts the least-recently-used entry once at capacity.
        guard.put(key, project_id.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;
    use tempfile::TempDir;

    fn temp_roots(count: usize) -> (TempDir, Vec<PathBuf>) {
        let dir = TempDir::new().unwrap();
        let roots = (0..count)
            .map(|i| {
                let root = dir.path().join(format!("root-{i}"));
                std::fs::create_dir_all(&root).unwrap();
                root
            })
            .collect();
        (dir, roots)
    }

    #[test]
    fn watcher_sync_is_idempotent_and_follows_root_changes() {
        let (_dir, roots) = temp_roots(2);
        let state = WatcherState::default();

        let one = vec![roots[0].clone()];
        assert_eq!(
            state.sync(|| Some(one.clone()), |_| {}),
            WatcherSync::Started(1)
        );
        assert_eq!(state.sync(|| Some(one), |_| {}), WatcherSync::Running);

        assert_eq!(
            state.sync(|| Some(roots.clone()), |_| {}),
            WatcherSync::Started(2)
        );
        assert_eq!(state.sync(|| Some(roots), |_| {}), WatcherSync::Running);

        assert!(state.stop());
        assert!(!state.stop());
    }

    /// Live refresh off stops a running watcher; on again starts it (#820).
    #[test]
    fn watcher_sync_with_live_refresh_off_runs_nothing() {
        let (_dir, roots) = temp_roots(1);
        let state = WatcherState::default();
        assert_eq!(
            state.sync(|| Some(roots.clone()), |_| {}),
            WatcherSync::Started(1)
        );
        assert_eq!(state.sync(|| None, |_| {}), WatcherSync::Off);
        assert!(!state.stop(), "the running watcher was stopped");
        assert_eq!(state.sync(|| Some(roots), |_| {}), WatcherSync::Started(1));
        assert!(state.stop());
    }

    #[test]
    fn live_refresh_is_on_unless_saved_off() {
        let dir = TempDir::new().unwrap();
        let user_data = dir.path().join("user-data.json");
        assert!(super::super::metadata::live_refresh_enabled_in(&user_data));
        for (settings, on) in [
            (r#"{"settings":{}}"#, true),
            (r#"{"settings":{"liveRefresh":true}}"#, true),
            (r#"{"settings":{"liveRefresh":false}}"#, false),
        ] {
            std::fs::write(&user_data, settings).unwrap();
            assert_eq!(
                super::super::metadata::live_refresh_enabled_in(&user_data),
                on,
                "{settings}"
            );
        }
    }

    #[test]
    fn watcher_sync_without_a_watchable_root_runs_nothing() {
        let (dir, roots) = temp_roots(1);
        let state = WatcherState::default();
        assert_eq!(state.sync(|| Some(roots), |_| {}), WatcherSync::Started(1));

        assert_eq!(
            state.sync(|| Some(Vec::new()), |_| {}),
            WatcherSync::Disabled
        );
        assert!(!state.stop(), "the old watcher is stopped, not kept");
        let missing = vec![dir.path().join("missing")];
        assert_eq!(state.sync(|| Some(missing), |_| {}), WatcherSync::Disabled);
        assert!(!state.stop());
    }

    #[test]
    fn watcher_retries_a_root_that_failed_to_register() {
        let (dir, mut roots) = temp_roots(1);
        let missing = dir.path().join("not-yet");
        roots.push(missing.clone());
        let state = WatcherState::default();

        assert_eq!(
            state.sync(|| Some(roots.clone()), |_| {}),
            WatcherSync::Started(1)
        );
        std::fs::create_dir(&missing).unwrap();
        assert_eq!(state.sync(|| Some(roots), |_| {}), WatcherSync::Started(2));
    }

    /// The frontend compares an event's paths with the listed project's `path`
    /// and session's `file_path` by strict equality, so a real watcher event
    /// must spell both exactly as the listing does.
    #[test]
    #[serial]
    fn an_append_is_reported_under_the_listed_project_and_session_paths() {
        let home = TempDir::new().unwrap();
        let home_path = strip_windows_extended_prefix(&home.path().canonicalize().unwrap());
        std::env::set_var("CCHV_TEST_HOME", &home_path);
        let project = home_path.join(".claude").join("projects").join("-tmp-app");
        std::fs::create_dir_all(&project).unwrap();
        let line = concat!(
            r#"{"type":"user","uuid":"u1","sessionId":"s1","cwd":"/tmp/app","#,
            r#""timestamp":"2026-12-01T00:00:00Z","message":{"role":"user","content":"hi"}}"#,
            "\n"
        );
        let session = project.join("s1.jsonl");
        std::fs::write(&session, line).unwrap();

        let claude = home_path.join(".claude").to_string_lossy().into_owned();
        let projects =
            tauri::async_runtime::block_on(crate::commands::project::scan_projects(claude))
                .unwrap();
        let listed =
            tauri::async_runtime::block_on(crate::commands::session::load_project_sessions_page(
                projects[0].path.clone(),
                None,
                None,
                None,
            ))
            .unwrap();

        let state = WatcherState::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let started = SystemTime::now();
        assert_eq!(
            state.sync(
                || Some(claude_watch_roots(&home_path, None)),
                move |event| {
                    if let Some(event) = file_watch_event_since(event, Some(started)) {
                        let _ = tx.send(event);
                    }
                },
            ),
            WatcherSync::Started(1)
        );
        std::fs::write(&session, line.repeat(2)).unwrap();
        let event = rx.recv_timeout(Duration::from_secs(10)).expect("no event");
        state.stop();

        assert_eq!(event.project_path, projects[0].path);
        assert_eq!(event.session_path, listed.sessions[0].file_path);
    }

    /// The same for folders entered with another case or other separators than
    /// the file system reports: the main folder and a custom directory.
    #[cfg(windows)]
    #[test]
    #[serial]
    fn an_append_is_reported_as_listed_for_folders_entered_in_another_spelling() {
        let temp = TempDir::new().unwrap();
        let home = strip_windows_extended_prefix(&temp.path().canonicalize().unwrap());
        std::env::set_var("CCHV_TEST_HOME", &home);
        let line = concat!(
            r#"{"type":"user","uuid":"u1","sessionId":"s1","cwd":"/tmp/app","#,
            r#""timestamp":"2026-12-01T00:00:00Z","message":{"role":"user","content":"hi"}}"#,
            "\n"
        );
        let entered: Vec<String> = ["Main-Claude", "Work-Claude"]
            .iter()
            .map(|name| {
                let project = home.join(name).join("projects").join("-Tmp-App");
                std::fs::create_dir_all(&project).unwrap();
                std::fs::write(project.join("s1.jsonl"), line).unwrap();
                home.join(name).to_string_lossy().to_lowercase()
            })
            .collect();
        let (main, custom) = (entered[0].clone(), entered[1].replace('\\', "/"));
        let config = home.join(".claude-history-viewer");
        std::fs::create_dir_all(&config).unwrap();
        let user_data = serde_json::json!({
            "settings": { "customClaudePaths": [{ "path": custom }] }
        });
        std::fs::write(config.join("user-data.json"), user_data.to_string()).unwrap();

        let state = WatcherState::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let started = SystemTime::now();
        let roots = claude_watch_roots(&home, Some(Path::new(&main)));
        assert_eq!(
            state.sync(
                || Some(roots),
                move |event| {
                    if let Some(event) = file_watch_event_since(event, Some(started)) {
                        let _ = tx.send(event);
                    }
                },
            ),
            WatcherSync::Started(2)
        );
        for folder in [main, custom] {
            let projects = crate::commands::project::scan_projects_blocking(folder);
            let listed = tauri::async_runtime::block_on(
                crate::commands::session::load_project_sessions_page(
                    projects[0].path.clone(),
                    None,
                    None,
                    None,
                ),
            )
            .unwrap();
            let session = listed.sessions[0].file_path.clone();
            std::fs::write(&session, line.repeat(2)).unwrap();
            let event = rx.recv_timeout(Duration::from_secs(10)).expect("no event");
            assert_eq!(event.project_path, projects[0].path);
            assert_eq!(event.session_path, session);
        }
        state.stop();
    }

    /// Without priming, a file's first event counts only when the file was
    /// written since the watcher started; later ones compare signatures.
    #[test]
    #[serial]
    fn an_unprimed_old_file_is_not_a_change_until_it_is_written() {
        let home = TempDir::new().unwrap();
        std::env::set_var("CCHV_TEST_HOME", home.path());
        let project = home.path().join(".claude").join("projects").join("p");
        std::fs::create_dir_all(&project).unwrap();
        let path = project.join("s.jsonl");
        std::fs::write(&path, "{}\n").unwrap();
        let event = DebouncedEvent {
            path: path.clone(),
            kind: DebouncedEventKind::Any,
        };

        let later = SystemTime::now() + Duration::from_secs(60);
        assert!(file_watch_event_since(&event, Some(later)).is_none());
        std::fs::write(&path, "{}\n{}\n").unwrap();
        assert!(file_watch_event_since(&event, Some(later)).is_some());

        let new_path = project.join("new.jsonl");
        std::fs::write(&new_path, "{}\n").unwrap();
        let new_file = DebouncedEvent {
            path: new_path,
            kind: DebouncedEventKind::Any,
        };
        assert!(file_watch_event_since(&new_file, Some(SystemTime::now())).is_some());
        assert!(file_watch_event_since(&new_file, Some(SystemTime::now())).is_none());
    }

    #[test]
    fn claude_watch_roots_has_default_and_valid_custom_roots() {
        let home = TempDir::new().unwrap();
        assert_eq!(claude_watch_roots(home.path(), None), Vec::<PathBuf>::new());
        let default = home.path().join(".claude").join("projects");
        std::fs::create_dir_all(&default).unwrap();
        assert_eq!(claude_watch_roots(home.path(), None), vec![default.clone()]);

        let custom = home.path().join("work-claude");
        std::fs::create_dir_all(custom.join("projects")).unwrap();
        let without_projects = home.path().join("empty-claude");
        std::fs::create_dir_all(&without_projects).unwrap();
        let config = home.path().join(".claude-history-viewer");
        std::fs::create_dir_all(&config).unwrap();
        let user_data = serde_json::json!({
            "settings": { "customClaudePaths": [
                { "path": custom.to_string_lossy(), "label": "Work" },
                { "path": without_projects.to_string_lossy(), "label": "Empty" },
                { "path": "relative/claude", "label": "Relative" },
            ]}
        });
        std::fs::write(config.join("user-data.json"), user_data.to_string()).unwrap();

        assert_eq!(
            claude_watch_roots(home.path(), None),
            vec![default.clone(), custom.join("projects")]
        );

        // The main folder chosen in the app, also when it is registered too.
        let main = home.path().join("main").join(".claude");
        std::fs::create_dir_all(main.join("projects")).unwrap();
        assert_eq!(
            claude_watch_roots(home.path(), Some(&main)),
            vec![
                main.join("projects"),
                custom.join("projects"),
                default.clone()
            ]
        );
        assert_eq!(
            claude_watch_roots(home.path(), Some(&custom)),
            vec![custom.join("projects"), default]
        );
    }

    #[test]
    fn the_main_claude_folder_is_read_from_the_saved_settings() {
        let dir = TempDir::new().unwrap();
        let settings = dir.path().join("settings.json");
        assert_eq!(saved_claude_folder_in(&settings), None);
        for (content, folder) in [
            (r#"{"claudePath":"/work/.claude"}"#, Some("/work/.claude")),
            (r#"{"claudePath":""}"#, None),
            ("{}", None),
            ("not json", None),
        ] {
            std::fs::write(&settings, content).unwrap();
            assert_eq!(
                saved_claude_folder_in(&settings),
                folder.map(PathBuf::from),
                "{content}"
            );
        }
    }

    /// Exit must not wait for a sync that is still asking the file system.
    #[test]
    fn stopping_on_exit_does_not_wait_for_a_running_sync() {
        let (_dir, roots) = temp_roots(1);
        let state = WatcherState::default();
        state.sync(
            || {
                // The lock is held here; waiting for it would never return.
                state.stop_on_exit();
                Some(roots.clone())
            },
            |_| {},
        );
        state.stop_on_exit();
        assert!(!state.stop());
    }

    /// Network roots are left out of the watcher (#819); local extended and
    /// device paths are not network paths.
    #[test]
    fn network_paths_are_recognised() {
        for path in [
            r"\\wsl.localhost\Ubuntu\home\u\.claude\projects",
            r"\\wsl$\Ubuntu\home\u\.claude\projects",
            r"\\server\share\.claude\projects",
            r"\\?\UNC\wsl.localhost\Ubuntu\home\u\.claude\projects",
        ] {
            assert!(is_network_path(path), "{path}");
        }
        for path in [
            r"C:\Users\u\.claude\projects",
            r"\\?\C:\Users\u\.claude\projects",
            r"\\.\pipe\x",
            "/home/u/.claude/projects",
        ] {
            assert!(!is_network_path(path), "{path}");
        }
    }

    #[test]
    fn test_extract_paths() {
        let path = PathBuf::from("/Users/test/.claude/projects/my-project/session.jsonl");
        let result = extract_paths(&path);

        assert!(result.is_some());
        let (project_path, session_path) = result.unwrap();

        assert!(project_path.ends_with("projects/my-project"));
        assert_eq!(session_path, path);
    }

    #[test]
    fn test_extract_paths_nested() {
        let path = PathBuf::from("/Users/test/.claude/projects/my-project/subfolder/session.jsonl");
        let result = extract_paths(&path);

        assert!(result.is_some());
        let (project_path, session_path) = result.unwrap();

        assert!(project_path.ends_with("projects/my-project"));
        assert_eq!(session_path, path);
    }

    #[test]
    fn test_extract_paths_invalid() {
        let path = PathBuf::from("/Users/test/session.jsonl");
        let result = extract_paths(&path);

        assert!(result.is_none());
    }

    /// `extract_pi_store_paths` canonicalizes internally, so on Windows its
    /// output carries `\\?\` even for a plain input path. The normalization
    /// `to_file_watch_event` applies to extractor output must remove it.
    #[cfg(windows)]
    #[test]
    fn test_pi_extractor_output_is_normalized_for_emitted_events() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("agent").join("sessions");
        let project = root.join("--Users-jack-my-proj");
        std::fs::create_dir_all(&project).unwrap();
        let file = project.join("2026-07-12T10-00-00_abc.jsonl");
        std::fs::write(&file, "{}\n").unwrap();

        let (project_path, session_path) = extract_pi_store_paths(&root, &file).unwrap();
        assert!(session_path.starts_with(r"\\?\"));

        let project_path = strip_extended_prefix_str(project_path);
        let session_path = strip_extended_prefix_str(session_path);
        assert!(!project_path.starts_with(r"\\?\"), "{project_path}");
        assert!(!session_path.starts_with(r"\\?\"), "{session_path}");
        assert!(session_path.ends_with(r"--Users-jack-my-proj\2026-07-12T10-00-00_abc.jsonl"));
    }

    /// The desktop watcher watches a canonicalized root, so on Windows its
    /// events arrive as `\\?\C:\...`. The emitted paths must match the plain
    /// form the frontend compares against.
    #[cfg(windows)]
    #[test]
    fn test_to_file_watch_event_emits_paths_without_extended_prefix() {
        let temp = TempDir::new().unwrap();
        std::env::set_var("CCHV_TEST_HOME", temp.path());
        let project_dir = temp
            .path()
            .join(".claude")
            .join("projects")
            .join("my-project");
        std::fs::create_dir_all(&project_dir).unwrap();
        let session_path = project_dir.join("session.jsonl");
        std::fs::write(&session_path, "{}\n").unwrap();

        let canonical = session_path.canonicalize().unwrap();
        assert!(canonical.to_string_lossy().starts_with(r"\\?\"));

        let event = to_file_watch_event(&DebouncedEvent {
            path: canonical,
            kind: DebouncedEventKind::Any,
        })
        .expect("a changed session file should produce an event");
        assert!(
            !event.session_path.starts_with(r"\\?\"),
            "{}",
            event.session_path
        );
        assert!(
            !event.project_path.starts_with(r"\\?\"),
            "{}",
            event.project_path
        );
        assert!(event.session_path.ends_with(r"my-project\session.jsonl"));
    }

    #[test]
    fn test_to_file_watch_event_ignores_unchanged_content_signature() {
        let temp = TempDir::new().unwrap();
        // Nothing here wants the home directory, but `to_file_watch_event`
        // resolves it while classifying the path. Point it at this test's own
        // temp dir so it cannot reach the developer's (#540).
        std::env::set_var("CCHV_TEST_HOME", temp.path());
        let project_dir = temp
            .path()
            .join(".claude")
            .join("projects")
            .join("my-project");
        std::fs::create_dir_all(&project_dir).unwrap();

        let session_path = project_dir.join("session.jsonl");
        std::fs::write(&session_path, "{}\n").unwrap();
        prime_watch_signatures(&project_dir);

        let unchanged = DebouncedEvent {
            path: session_path.clone(),
            kind: DebouncedEventKind::Any,
        };
        assert!(to_file_watch_event(&unchanged).is_none());

        std::fs::write(&session_path, "{}\n{\"type\":\"user\"}\n").unwrap();
        let changed = DebouncedEvent {
            path: session_path.clone(),
            kind: DebouncedEventKind::Any,
        };
        assert!(to_file_watch_event(&changed).is_some());

        let repeated = DebouncedEvent {
            path: session_path,
            kind: DebouncedEventKind::Any,
        };
        assert!(to_file_watch_event(&repeated).is_none());
    }

    #[test]
    fn a_deleted_session_file_is_reported_as_removed() {
        let temp = TempDir::new().unwrap();
        std::env::set_var("CCHV_TEST_HOME", temp.path());
        let project = temp.path().join(".claude/projects/my-project");
        std::fs::create_dir_all(&project).unwrap();
        let session = project.join("gone.jsonl");
        std::fs::write(&session, "{}\n").unwrap();
        let report = |path: &Path| {
            to_file_watch_event(&DebouncedEvent {
                path: path.to_path_buf(),
                kind: DebouncedEventKind::Any,
            })
            .unwrap()
        };

        assert!(!report(&session).removed);
        std::fs::remove_file(&session).unwrap();
        let removed = report(&session);
        assert!(removed.removed);
        assert_eq!(removed.session_path, session.to_string_lossy());
        assert_eq!(serde_json::to_value(&removed).unwrap()["removed"], true);

        // A store's files name no single session.
        let store = temp.path().join(".local/share/opencode/opencode.db-wal");
        assert!(!report(&store).removed);
    }

    #[test]
    #[serial]
    fn copilot_session_logs_are_reported() {
        // The other providers' stores are asked first, under the home folder.
        let _home = crate::test_utils::SandboxHome::new();
        // Under a folder named `projects`, which must not make it a Claude file.
        let session = Path::new("/projects/.copilot/session-state/s1");
        let log = session.join("events.jsonl");
        assert_eq!(
            extract_provider_paths(&log),
            Some((
                "copilot-cli://watch".to_string(),
                log.to_string_lossy().to_string()
            ))
        );
        assert!(extract_copilot_paths(&session.join("files/events.jsonl")).is_none());
        assert!(extract_copilot_paths(&session.join("debug.jsonl")).is_none());
    }

    #[test]
    fn test_extract_codex_paths() {
        let path = PathBuf::from("/Users/test/.codex/sessions/2025/10/rollout-abc.jsonl");
        let result = extract_codex_paths(&path).unwrap();

        assert_eq!(result.0, "codex://watch");
        assert_eq!(result.1, path.to_string_lossy());
    }

    #[test]
    #[serial]
    fn test_extract_pi_store_paths_matches_direct_session_files_only() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("agent").join("sessions");
        let project = root.join("--Users-jack-my-proj");
        std::fs::create_dir_all(&project).unwrap();
        let file = project.join("2026-07-12T10-00-00_abc.jsonl");
        std::fs::write(&file, "{}\n").unwrap();

        let (project_path, session_path) = extract_pi_store_paths(&root, &file).unwrap();
        assert_eq!(
            project_path,
            project.canonicalize().unwrap().to_string_lossy()
        );
        assert_eq!(session_path, file.canonicalize().unwrap().to_string_lossy());

        // Nested deeper than <project>/<file>.jsonl is not a Pi transcript.
        let nested = project.join("sub").join("x.jsonl");
        std::fs::create_dir_all(nested.parent().unwrap()).unwrap();
        std::fs::write(&nested, "{}\n").unwrap();
        assert!(extract_pi_store_paths(&root, &nested).is_none());

        // A file directly in the root (no project dir) is rejected too.
        let shallow = root.join("stray.jsonl");
        std::fs::write(&shallow, "{}\n").unwrap();
        assert!(extract_pi_store_paths(&root, &shallow).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn test_extract_pi_store_paths_rejects_symlinked_project_dir() {
        use std::os::unix::fs as unix_fs;

        let temp = TempDir::new().unwrap();
        let root = temp.path().join("agent").join("sessions");
        std::fs::create_dir_all(&root).unwrap();

        let outside = TempDir::new().unwrap();
        let real_project = outside.path().join("proj");
        std::fs::create_dir_all(&real_project).unwrap();
        let file = real_project.join("s.jsonl");
        std::fs::write(&file, "{}\n").unwrap();

        let link = root.join("linked-proj");
        unix_fs::symlink(&real_project, &link).unwrap();

        assert!(extract_pi_store_paths(&root, &link.join("s.jsonl")).is_none());
    }

    #[test]
    fn test_extract_kimi_context_paths() {
        let temp = TempDir::new().unwrap();
        let old_kimi_home = std::env::var_os("KIMI_HOME");
        std::env::set_var("KIMI_HOME", temp.path());

        let path = temp
            .path()
            .join("sessions")
            .join("project_hash")
            .join("session_1")
            .join("context.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{}\n").unwrap();

        let result = extract_provider_paths(&path).unwrap();

        if let Some(kimi_home) = old_kimi_home {
            std::env::set_var("KIMI_HOME", kimi_home);
        } else {
            std::env::remove_var("KIMI_HOME");
        }

        assert_eq!(
            result.0,
            format!(
                "kimi://{}",
                temp.path()
                    .canonicalize()
                    .unwrap()
                    .join("sessions/project_hash")
                    .display()
            )
        );
        assert_eq!(
            result.1,
            temp.path()
                .canonicalize()
                .unwrap()
                .join("sessions/project_hash/session_1")
                .to_string_lossy()
        );
    }

    #[test]
    #[serial]
    fn test_extract_kimi_state_paths() {
        let temp = TempDir::new().unwrap();
        let old_kimi_home = std::env::var_os("KIMI_HOME");
        std::env::set_var("KIMI_HOME", temp.path());

        let path = temp
            .path()
            .join("sessions")
            .join("project_hash")
            .join("session_1")
            .join("state.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{}\n").unwrap();

        let result = extract_provider_paths(&path).unwrap();

        if let Some(kimi_home) = old_kimi_home {
            std::env::set_var("KIMI_HOME", kimi_home);
        } else {
            std::env::remove_var("KIMI_HOME");
        }

        assert_eq!(
            result.0,
            format!(
                "kimi://{}",
                temp.path()
                    .canonicalize()
                    .unwrap()
                    .join("sessions/project_hash")
                    .display()
            )
        );
        assert_eq!(
            result.1,
            temp.path()
                .canonicalize()
                .unwrap()
                .join("sessions/project_hash/session_1")
                .to_string_lossy()
        );
    }

    #[test]
    #[serial]
    fn test_extract_kimi_paths_from_custom_home() {
        let temp = TempDir::new().unwrap();
        let old_kimi_home = std::env::var_os("KIMI_HOME");
        std::env::set_var("KIMI_HOME", temp.path());

        let path = temp
            .path()
            .join("sessions")
            .join("project_hash")
            .join("session_1")
            .join("wire.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{}\n").unwrap();

        let result = extract_provider_paths(&path);

        if let Some(kimi_home) = old_kimi_home {
            std::env::set_var("KIMI_HOME", kimi_home);
        } else {
            std::env::remove_var("KIMI_HOME");
        }

        let result = result.unwrap();
        assert_eq!(
            result.0,
            format!(
                "kimi://{}",
                temp.path()
                    .canonicalize()
                    .unwrap()
                    .join("sessions/project_hash")
                    .display()
            )
        );
        assert_eq!(
            result.1,
            temp.path()
                .canonicalize()
                .unwrap()
                .join("sessions/project_hash/session_1")
                .to_string_lossy()
        );
    }

    #[test]
    fn test_extract_opencode_session_paths() {
        let path = PathBuf::from(
            "/Users/test/.local/share/opencode/storage/session/project_1/session_1.json",
        );
        let result = extract_opencode_paths(&path).unwrap();

        assert_eq!(result.0, "opencode://project_1");
        assert_eq!(result.1, "opencode://project_1/session_1");
    }

    #[test]
    fn test_extract_opencode_db_event_emits_opencode_wildcard() {
        for name in ["opencode.db", "opencode.db-wal"] {
            let path = PathBuf::from("/Users/test/.local/share/opencode").join(name);
            let result = extract_provider_paths(&path).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(
                result,
                ("opencode://*".to_string(), "opencode://*".to_string())
            );
        }
    }

    /// Kilo Code's OpenCode-core store lives in `kilo.db`; before this branch
    /// existed the filename fell through to `None` and live refresh never
    /// fired for Kilo (PR #580 review).
    #[test]
    fn test_extract_kilo_db_event_emits_kilo_wildcard() {
        for name in ["kilo.db", "kilo.db-wal"] {
            let path = PathBuf::from("/Users/test/.local/share/kilo").join(name);
            let result = extract_provider_paths(&path).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(result, ("kilo://*".to_string(), "kilo://*".to_string()));
        }
    }

    #[test]
    fn test_extract_db_event_ignores_unknown_stores() {
        let path = PathBuf::from("/Users/test/.local/share/other/other.db");
        assert!(extract_provider_paths(&path).is_none());
    }

    #[test]
    fn test_extract_opencode_message_paths_with_manifest_lookup() {
        let temp = TempDir::new().unwrap();
        let storage = temp.path().join("storage");
        let session_dir = storage.join("session").join("project_1");
        let message_dir = storage.join("message").join("session_1");

        std::fs::create_dir_all(&session_dir).unwrap();
        std::fs::create_dir_all(&message_dir).unwrap();
        std::fs::write(session_dir.join("session_1.json"), "{}").unwrap();
        std::fs::write(message_dir.join("msg_1.json"), "{}").unwrap();

        let path = message_dir.join("msg_1.json");
        let result = extract_opencode_paths(&path).unwrap();

        assert_eq!(result.0, "opencode://project_1");
        assert_eq!(result.1, "opencode://project_1/session_1");
    }

    /// Regression test for the unbounded-cache memory leak: the `OpenCode`
    /// session-project cache must evict entries once it reaches its capacity
    /// so that long-running watcher activity cannot grow it without bound.
    /// Before the LRU fix this used a plain `HashMap`, so `len()` would equal
    /// the full insert count (10,100) and this assertion would fail.
    #[test]
    #[serial]
    fn test_opencode_cache_is_bounded() {
        let cache = OPENCODE_SESSION_PROJECT_CACHE.get_or_init(create_opencode_cache);
        let mut guard = cache.lock().unwrap();
        guard.clear();

        for i in 0..10_100 {
            guard.put(format!("key_{i}"), format!("value_{i}"));
        }

        assert!(
            guard.len() <= 10_000,
            "OpenCode cache must stay bounded at 10,000 entries, got {}",
            guard.len()
        );
    }
}

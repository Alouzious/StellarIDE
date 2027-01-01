use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{anyhow, Context};
use dashmap::DashMap;
use portable_pty::{CommandBuilder, NativePtySystem, PtySize, PtySystem};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot, watch, Mutex};
use uuid::Uuid;

use crate::{
    config::Config,
    models::project_file::ProjectFile,
    services::collab::{CollabMessage, RoomKey},
    services::soroban,
    AppState,
};
use yrs::{GetString, Transact};

const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const MAX_SESSIONS_PER_USER: usize = 5;
const READ_BUF: usize = 4096;
const WORKSPACE_SYNC_INTERVAL: Duration = Duration::from_secs(2);
const MAX_WORKSPACE_FILES: usize = 10_000;
const MAX_SYNC_FILE_BYTES: u64 = 1024 * 1024;
const MAX_SYNC_TOTAL_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct SessionKey {
    pub project_id: Uuid,
    pub user_id: Uuid,
    pub session_id: String,
}

pub struct TerminalState {
    sessions: DashMap<SessionKey, Arc<SessionEntry>>,
    workspace_locks: DashMap<Uuid, Arc<Mutex<()>>>,
    workspace_syncs: DashMap<Uuid, Arc<Mutex<WorkspaceSyncState>>>,
}

#[derive(Default)]
struct WorkspaceSyncState {
    baseline: HashMap<String, SyncFile>,
    last_sync: Option<Instant>,
}

struct SessionEntry {
    kill_tx: Mutex<Option<oneshot::Sender<()>>>,
    last_activity: Mutex<Instant>,
    finished: watch::Sender<bool>,
}

impl TerminalState {
    pub fn new() -> Self {
        Self {
            sessions: DashMap::new(),
            workspace_locks: DashMap::new(),
            workspace_syncs: DashMap::new(),
        }
    }

    pub fn session_count_for_project(&self, project_id: Uuid) -> usize {
        self.sessions
            .iter()
            .filter(|entry| entry.key().project_id == project_id)
            .count()
    }

    pub fn session_count_for_user(&self, project_id: Uuid, user_id: Uuid) -> usize {
        self.sessions
            .iter()
            .filter(|entry| entry.key().project_id == project_id && entry.key().user_id == user_id)
            .count()
    }

    pub fn register(&self, key: SessionKey, kill_tx: oneshot::Sender<()>) {
        let (finished, _) = watch::channel(false);
        self.sessions.insert(
            key,
            Arc::new(SessionEntry {
                kill_tx: Mutex::new(Some(kill_tx)),
                last_activity: Mutex::new(Instant::now()),
                finished,
            }),
        );
    }

    fn workspace_lock(&self, project_id: Uuid) -> Arc<Mutex<()>> {
        self.workspace_locks
            .entry(project_id)
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    fn workspace_sync_state(&self, project_id: Uuid) -> Arc<Mutex<WorkspaceSyncState>> {
        self.workspace_syncs
            .entry(project_id)
            .or_insert_with(|| Arc::new(Mutex::new(WorkspaceSyncState::default())))
            .clone()
    }

    fn clear_workspace_sync_state(&self, project_id: Uuid) {
        self.workspace_syncs.remove(&project_id);
    }

    pub async fn touch(&self, key: &SessionKey) {
        if let Some(entry) = self.sessions.get(key) {
            *entry.last_activity.lock().await = Instant::now();
        }
    }

    pub async fn remove(&self, key: &SessionKey) {
        if let Some((_, entry)) = self.sessions.remove(key) {
            entry.finished.send_replace(true);
        }
    }

    async fn request_stop(&self, key: &SessionKey) {
        if let Some(entry) = self.sessions.get(key) {
            if let Some(tx) = entry.kill_tx.lock().await.take() {
                let _ = tx.send(());
            }
        }
    }

    pub async fn kill_existing_session(&self, key: &SessionKey) {
        let Some(entry) = self.sessions.get(key).map(|entry| entry.value().clone()) else {
            return;
        };
        let mut finished = entry.finished.subscribe();
        self.request_stop(key).await;
        loop {
            if *finished.borrow() || finished.changed().await.is_err() {
                break;
            }
        }
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerminalControlMessage {
    Resize { cols: u16, rows: u16 },
    Share { enabled: bool },
}

pub async fn sync_terminal_workspace(
    project_id: Uuid,
    files: &[ProjectFile],
    sdk_version: &str,
    require_cargo_toml: bool,
) -> anyhow::Result<PathBuf> {
    let root = workspace_root(project_id);
    if root.exists() {
        tokio::fs::remove_dir_all(&root).await.ok();
    }
    tokio::fs::create_dir_all(&root).await?;

    let mut has_cargo_toml = false;
    for file in files {
        let safe_path = soroban::sanitize_relative_path(&file.file_path)
            .with_context(|| format!("Invalid file path {}", file.file_path))?;
        if !is_syncable_path(&safe_path) {
            continue;
        }
        if safe_path == Path::new("Cargo.toml") {
            has_cargo_toml = true;
        }
        let destination = root.join(&safe_path);
        if let Some(parent) = destination.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(destination, &file.content).await?;
    }

    if !has_cargo_toml {
        if require_cargo_toml {
            soroban::cleanup_workspace(&root).await;
            return Err(anyhow!(soroban::NO_CARGO_MSG));
        }
        tokio::fs::write(
            root.join("Cargo.toml"),
            soroban::default_cargo_toml_content(sdk_version),
        )
        .await?;
        tokio::fs::create_dir_all(root.join("src")).await?;
        tokio::fs::write(root.join("src/lib.rs"), soroban::default_contract_content()).await?;
    }

    Ok(root)
}

fn workspace_root(project_id: Uuid) -> PathBuf {
    std::env::temp_dir()
        .join("stellaride")
        .join("projects")
        .join(project_id.to_string())
        .join("terminal")
}

async fn write_bashrc(rcfile: &Path) -> anyhow::Result<()> {
    let bashrc = r#"# StellarIDE interactive terminal
export TERM=xterm-256color
export COLORTERM=truecolor
export HISTFILE="$HOME/.bash_history"
export PATH="/usr/local/cargo/bin:/usr/local/bin:/usr/bin:/bin:$PATH"
export PS1="\[\033[1;34m\]\w\[\033[0m\] \$ "

if ! command -v stellar >/dev/null 2>&1 && command -v soroban >/dev/null 2>&1; then
  alias stellar=soroban
fi

help() {
  cat <<'EOF'
StellarIDE Terminal - Available Commands:

Stellar:
  stellar --help
  stellar contract --help
  stellar contract invoke --help
  stellar network --help

Rust / Soroban:
  cargo build --target wasm32-unknown-unknown --release
  cargo test
  cargo fmt
  cargo clippy

Project:
  pwd, ls -la, cat <file>, git status, git diff

Shell file changes are synced to the IDE project automatically.
EOF
}

clear
echo "Welcome to StellarIDE Terminal"
echo "Project workspace: $(pwd)"
echo "Type 'help' for Stellar and project command examples"
echo ""
"#;
    if let Some(parent) = rcfile.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(rcfile)
        .await?;
    if let Err(error) = async {
        file.write_all(bashrc.as_bytes()).await?;
        file.flush().await?;
        Ok::<(), anyhow::Error>(())
    }
    .await
    {
        if let Err(cleanup_error) = tokio::fs::remove_file(rcfile).await {
            if cleanup_error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(error = %cleanup_error, "Could not clean up terminal configuration");
            }
        }
        return Err(error);
    }

    Ok(())
}

fn build_shell_command(
    config: &Config,
    workspace: &Path,
    local_home: &Path,
    rcfile: &Path,
) -> CommandBuilder {
    if config.soroban_execution_mode.eq_ignore_ascii_case("local") {
        let mut cmd = CommandBuilder::new("bash");
        cmd.arg("--noprofile");
        cmd.arg("--rcfile");
        cmd.arg(rcfile);
        cmd.arg("-i");
        cmd.cwd(workspace);
        cmd.env("TERM", "xterm-256color");
        cmd.env("PATH", "/usr/local/cargo/bin:/usr/local/bin:/usr/bin:/bin");
        cmd.env("HOME", local_home);
        cmd.env("CARGO_HOME", local_home.join(".cargo"));
        cmd
    } else {
        let mount = format!("{}:/workspace", workspace.display());
        let mut cmd = CommandBuilder::new("docker");
        cmd.arg("run");
        cmd.arg("-i");
        cmd.arg("-t");
        cmd.arg("--rm");
        cmd.arg("--cap-drop=ALL");
        cmd.arg("--security-opt=no-new-privileges");
        cmd.arg("--pids-limit=256");
        cmd.arg("--memory=4g");
        cmd.arg("--cpus=2");
        cmd.arg("-v");
        cmd.arg(mount);
        cmd.arg("-v");
        cmd.arg(format!("{}:/tmp/stellaride.bashrc:ro", rcfile.display()));
        cmd.arg("-w");
        cmd.arg("/workspace");
        cmd.arg("-e");
        cmd.arg("TERM=xterm-256color");
        cmd.arg("-e");
        cmd.arg("HOME=/tmp");
        cmd.arg("-e");
        cmd.arg("CARGO_HOME=/usr/local/cargo");
        cmd.arg(&config.soroban_docker_image);
        cmd.arg("bash");
        cmd.arg("--noprofile");
        cmd.arg("--rcfile");
        cmd.arg("/tmp/stellaride.bashrc");
        cmd.arg("-i");
        cmd
    }
}

pub struct PtySession {
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    resize: Arc<Mutex<Box<dyn portable_pty::MasterPty + Send>>>,
    _child: Arc<Mutex<Box<dyn portable_pty::Child + Send + Sync>>>,
}

pub fn spawn_pty_session(
    config: &Config,
    workspace: &Path,
    local_home: &Path,
    rcfile: &Path,
    cols: u16,
    rows: u16,
) -> anyhow::Result<(PtySession, mpsc::UnboundedReceiver<Vec<u8>>)> {
    let pty_system = NativePtySystem::default();
    let pair = pty_system.openpty(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    })?;

    let cmd = build_shell_command(config, workspace, local_home, rcfile);
    let child = pair.slave.spawn_command(cmd)?;
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader()?;
    let writer = pair.master.take_writer()?;
    let master = pair.master;

    let (tx, rx) = mpsc::unbounded_channel();

    std::thread::spawn(move || {
        let mut buf = [0u8; READ_BUF];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    Ok((
        PtySession {
            writer: Arc::new(Mutex::new(writer)),
            resize: Arc::new(Mutex::new(master)),
            _child: Arc::new(Mutex::new(child)),
        },
        rx,
    ))
}

#[derive(Clone)]
struct SyncFile {
    content: String,
    language: String,
}

#[derive(Default)]
struct WorkspaceSnapshot {
    present_paths: HashSet<String>,
    text_files: HashMap<String, String>,
}

fn is_syncable_path(path: &Path) -> bool {
    let ignored_directories = [
        ".cache",
        ".cargo",
        ".config",
        ".git",
        ".stellar",
        "build",
        "coverage",
        "dist",
        "node_modules",
        "target",
    ];

    if path.components().any(|component| {
        let Some(name) = component.as_os_str().to_str() else {
            return true;
        };
        ignored_directories.contains(&name)
    }) {
        return false;
    }

    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };

    if matches!(
        name,
        ".bash_history" | ".bash_profile" | ".bashrc" | ".profile"
    ) || (name.starts_with(".env.") && name != ".env.example")
        || name == ".env"
    {
        return false;
    }

    path.extension().is_none_or(|extension| extension != "wasm")
}

fn language_for_path(path: &str) -> String {
    match Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
    {
        Some("rs") => "rust",
        Some("toml") => "toml",
        Some("js" | "jsx" | "mjs" | "cjs") => "javascript",
        Some("ts" | "tsx") => "typescript",
        Some("json") => "json",
        Some("md") => "markdown",
        Some("html") => "html",
        Some("css") => "css",
        Some("yml" | "yaml") => "yaml",
        Some("sh") => "shell",
        _ => "plaintext",
    }
    .into()
}

async fn scan_workspace(workspace: &Path) -> anyhow::Result<WorkspaceSnapshot> {
    let mut snapshot = WorkspaceSnapshot::default();
    let mut pending = vec![workspace.to_path_buf()];
    let mut total_bytes = 0u64;

    while let Some(directory) = pending.pop() {
        let mut entries = tokio::fs::read_dir(directory).await?;
        while let Some(entry) = entries.next_entry().await? {
            let file_type = entry.file_type().await?;
            if file_type.is_symlink() {
                continue;
            }

            let path = entry.path();
            let relative = path.strip_prefix(workspace)?;
            if !is_syncable_path(relative) {
                continue;
            }

            if file_type.is_dir() {
                pending.push(path);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }

            let Some(relative) = relative.to_str() else {
                continue;
            };
            let relative = soroban::sanitize_relative_path(relative)?;
            let file_path = relative.to_string_lossy().replace('\\', "/");
            snapshot.present_paths.insert(file_path.clone());
            if snapshot.present_paths.len() > MAX_WORKSPACE_FILES {
                return Err(anyhow!(
                    "Terminal workspace exceeds the {MAX_WORKSPACE_FILES}-file sync limit"
                ));
            }

            let metadata = entry.metadata().await?;
            if metadata.len() > MAX_SYNC_FILE_BYTES {
                continue;
            }
            total_bytes = total_bytes.saturating_add(metadata.len());
            if total_bytes > MAX_SYNC_TOTAL_BYTES {
                return Err(anyhow!(
                    "Terminal workspace exceeds the {} MiB sync limit",
                    MAX_SYNC_TOTAL_BYTES / 1024 / 1024
                ));
            }

            let bytes = tokio::fs::read(path).await?;
            if bytes.len() as u64 > MAX_SYNC_FILE_BYTES {
                continue;
            }
            if let Ok(content) = String::from_utf8(bytes) {
                snapshot.text_files.insert(file_path, content);
            }
        }
    }

    Ok(snapshot)
}

async fn load_sync_files(
    state: &AppState,
    project_id: Uuid,
) -> anyhow::Result<HashMap<String, SyncFile>> {
    let files =
        sqlx::query_as::<_, ProjectFile>("SELECT * FROM project_files WHERE project_id = $1")
            .bind(project_id)
            .fetch_all(&state.db)
            .await?;

    Ok(sync_files_from_project_files(files))
}

fn sync_files_from_project_files(files: Vec<ProjectFile>) -> HashMap<String, SyncFile> {
    files
        .into_iter()
        .filter(|file| {
            is_syncable_path(Path::new(&file.file_path))
                && file.content.len() as u64 <= MAX_SYNC_FILE_BYTES
        })
        .map(|file| {
            (
                file.file_path,
                SyncFile {
                    content: file.content,
                    language: file.language,
                },
            )
        })
        .collect()
}

fn collab_content_matches(
    state: &AppState,
    project_id: Uuid,
    file_path: &str,
    expected: &[&str],
) -> anyhow::Result<bool> {
    let key = RoomKey {
        project_id,
        file_path: file_path.to_string(),
    };
    let Some(room) = state
        .collab
        .rooms
        .get(&key)
        .map(|room| room.value().clone())
    else {
        return Ok(true);
    };

    let doc = room
        .ydoc
        .lock()
        .map_err(|_| anyhow!("Collaboration document lock was poisoned"))?;
    let text = doc.get_or_insert_text("monaco");
    let transaction = doc.transact();
    let current = text.get_string(&transaction);
    Ok(expected.iter().any(|content| *content == current))
}

async fn write_workspace_file(
    workspace: &Path,
    file_path: &str,
    content: &str,
) -> anyhow::Result<()> {
    let destination = safe_workspace_path(workspace, file_path).await?;
    if let Some(parent) = destination.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(destination, content).await?;
    Ok(())
}

async fn safe_workspace_path(workspace: &Path, file_path: &str) -> anyhow::Result<PathBuf> {
    let safe_path = soroban::sanitize_relative_path(file_path)?;
    let mut current = workspace.to_path_buf();
    for component in safe_path.components() {
        current.push(component);
        match tokio::fs::symlink_metadata(&current).await {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(anyhow!("Refusing to sync through a symbolic link"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(workspace.join(safe_path))
}

async fn persist_terminal_file(
    state: &AppState,
    project_id: Uuid,
    file_path: &str,
    content: &str,
    language: &str,
    action: &str,
    expected_content: Option<&str>,
) -> anyhow::Result<bool> {
    let result = if let Some(expected_content) = expected_content {
        sqlx::query(
            "UPDATE project_files SET content = $1, language = $2, updated_at = NOW()
             WHERE project_id = $3 AND file_path = $4 AND content = $5",
        )
        .bind(content)
        .bind(language)
        .bind(project_id)
        .bind(file_path)
        .bind(expected_content)
        .execute(&state.db)
        .await?
    } else {
        sqlx::query(
            r#"INSERT INTO project_files (id, project_id, file_path, content, language, created_at, updated_at)
               VALUES ($1, $2, $3, $4, $5, NOW(), NOW())
               ON CONFLICT (project_id, file_path) DO NOTHING"#,
        )
        .bind(Uuid::new_v4())
        .bind(project_id)
        .bind(file_path)
        .bind(content)
        .bind(language)
        .execute(&state.db)
        .await?
    };
    if result.rows_affected() == 0 {
        return Ok(false);
    }

    state.collab.broadcast_project(
        project_id,
        &CollabMessage::FileTreeUpdate {
            user_id: Uuid::nil(),
            action: action.into(),
            file_path: file_path.into(),
            content: Some(content.into()),
            language: Some(language.into()),
            old_path: None,
        },
    );
    Ok(true)
}

async fn sync_workspace_files(
    state: &AppState,
    project_id: Uuid,
    workspace: &Path,
    baseline: &mut HashMap<String, SyncFile>,
) -> anyhow::Result<Vec<String>> {
    let workspace_snapshot = scan_workspace(workspace).await?;
    let database_files = load_sync_files(state, project_id).await?;
    let mut paths: HashSet<String> = baseline.keys().cloned().collect();
    paths.extend(workspace_snapshot.present_paths.iter().cloned());
    paths.extend(database_files.keys().cloned());
    let mut paths: Vec<String> = paths.into_iter().collect();
    paths.sort_unstable();

    let mut conflicts = Vec::new();
    for file_path in paths {
        let previous = baseline.get(&file_path).cloned();
        let current = workspace_snapshot.text_files.get(&file_path);
        let is_present = workspace_snapshot.present_paths.contains(&file_path);
        let stored = database_files.get(&file_path);

        if is_present && current.is_none() {
            continue;
        }

        match (previous, current, is_present, stored) {
            (Some(previous), Some(current), _, Some(stored))
                if current == &previous.content && stored.content == previous.content =>
            {
                baseline.insert(file_path, stored.clone());
            }
            (Some(previous), Some(current), _, Some(stored)) if current == &previous.content => {
                if collab_content_matches(
                    state,
                    project_id,
                    &file_path,
                    &[&previous.content, &stored.content],
                )? {
                    write_workspace_file(workspace, &file_path, &stored.content).await?;
                    baseline.insert(file_path, stored.clone());
                } else {
                    conflicts.push(file_path);
                }
            }
            (Some(previous), Some(current), _, Some(stored))
                if stored.content == previous.content =>
            {
                if collab_content_matches(
                    state,
                    project_id,
                    &file_path,
                    &[&previous.content, current],
                )? {
                    let saved = persist_terminal_file(
                        state,
                        project_id,
                        &file_path,
                        current,
                        &stored.language,
                        "update",
                        Some(&previous.content),
                    )
                    .await?;
                    if saved {
                        baseline.insert(
                            file_path,
                            SyncFile {
                                content: current.clone(),
                                language: stored.language.clone(),
                            },
                        );
                    } else {
                        conflicts.push(file_path);
                    }
                } else {
                    conflicts.push(file_path);
                }
            }
            (Some(_previous), Some(current), _, Some(stored)) if stored.content == *current => {
                baseline.insert(file_path, stored.clone());
            }
            (Some(previous), Some(current), _, Some(_)) => {
                let _ = (previous, current);
                conflicts.push(file_path);
            }
            (Some(previous), Some(current), _, None) if current == &previous.content => {
                if collab_content_matches(state, project_id, &file_path, &[&previous.content])? {
                    let safe_path = safe_workspace_path(workspace, &file_path).await?;
                    if let Err(error) = tokio::fs::remove_file(safe_path).await {
                        if error.kind() != std::io::ErrorKind::NotFound {
                            return Err(error.into());
                        }
                    }
                    baseline.remove(&file_path);
                } else {
                    conflicts.push(file_path);
                }
            }
            (Some(previous), Some(current), _, None) => {
                let _ = (previous, current);
                conflicts.push(file_path);
            }
            (Some(previous), None, false, Some(stored)) if stored.content == previous.content => {
                if collab_content_matches(state, project_id, &file_path, &[&previous.content])? {
                    let deleted = sqlx::query(
                        "DELETE FROM project_files WHERE project_id = $1 AND file_path = $2 AND content = $3",
                    )
                    .bind(project_id)
                    .bind(&file_path)
                    .bind(&previous.content)
                    .execute(&state.db)
                    .await?;
                    if deleted.rows_affected() > 0 {
                        state.collab.broadcast_project(
                            project_id,
                            &CollabMessage::FileTreeUpdate {
                                user_id: Uuid::nil(),
                                action: "delete".into(),
                                file_path: file_path.clone(),
                                content: None,
                                language: None,
                                old_path: None,
                            },
                        );
                        baseline.remove(&file_path);
                    } else {
                        conflicts.push(file_path);
                    }
                } else {
                    conflicts.push(file_path);
                }
            }
            (Some(_), None, false, None) => {
                baseline.remove(&file_path);
            }
            (Some(_), None, false, Some(_)) => conflicts.push(file_path),
            (Some(_), None, true, _) => {}
            (None, Some(current), _, Some(stored)) if current == &stored.content => {
                baseline.insert(file_path, stored.clone());
            }
            (None, Some(current), _, None) => {
                let language = language_for_path(&file_path);
                if collab_content_matches(state, project_id, &file_path, &["", current])? {
                    let created = persist_terminal_file(
                        state, project_id, &file_path, current, &language, "create", None,
                    )
                    .await?;
                    if created {
                        baseline.insert(
                            file_path,
                            SyncFile {
                                content: current.clone(),
                                language,
                            },
                        );
                    } else {
                        conflicts.push(file_path);
                    }
                } else {
                    conflicts.push(file_path);
                }
            }
            (None, Some(_), _, Some(_)) => conflicts.push(file_path),
            (None, None, false, Some(stored)) => {
                write_workspace_file(workspace, &file_path, &stored.content).await?;
                baseline.insert(file_path, stored.clone());
            }
            _ => {}
        }
    }

    Ok(conflicts)
}

pub async fn run_session(
    state: AppState,
    project_id: Uuid,
    user_id: Uuid,
    user_name: String,
    session_id: String,
    ws_tx: mpsc::UnboundedSender<axum::extract::ws::Message>,
    mut ws_rx: mpsc::UnboundedReceiver<axum::extract::ws::Message>,
    require_cargo: bool,
    cols: u16,
    rows: u16,
) -> anyhow::Result<()> {
    let key = SessionKey {
        project_id,
        user_id,
        session_id: session_id.clone(),
    };

    let workspace_lock = state.terminal.workspace_lock(project_id);
    let workspace_guard = workspace_lock.lock().await;
    if state.terminal.sessions.contains_key(&key) {
        return Err(anyhow!("Terminal session is already running"));
    }
    if state.terminal.session_count_for_user(project_id, user_id) >= MAX_SESSIONS_PER_USER {
        return Err(anyhow!(
            "Maximum terminal sessions reached ({MAX_SESSIONS_PER_USER})"
        ));
    }

    let is_first_session = state.terminal.session_count_for_project(project_id) == 0;
    let workspace_sync = state.terminal.workspace_sync_state(project_id);
    let resume_workspace = if is_first_session {
        let sync = workspace_sync.lock().await;
        sync.last_sync.is_some() && workspace_root(project_id).exists()
    } else {
        false
    };
    let workspace = if is_first_session && !resume_workspace {
        let files =
            sqlx::query_as::<_, ProjectFile>("SELECT * FROM project_files WHERE project_id = $1")
                .bind(project_id)
                .fetch_all(&state.db)
                .await?;
        let workspace = sync_terminal_workspace(
            project_id,
            &files,
            &state.config.soroban_sdk_version,
            require_cargo,
        )
        .await?;
        let mut sync = workspace_sync.lock().await;
        sync.baseline = sync_files_from_project_files(files);
        sync.last_sync = Some(Instant::now());
        workspace
    } else {
        workspace_root(project_id)
    };

    let local_execution = state
        .config
        .soroban_execution_mode
        .eq_ignore_ascii_case("local");
    let local_home = std::env::temp_dir()
        .join("stellaride")
        .join("terminal-homes")
        .join(Uuid::new_v4().to_string());
    let rcfile = std::env::temp_dir()
        .join("stellaride")
        .join("terminal-configs")
        .join(format!("{}.bashrc", Uuid::new_v4()));
    if local_execution {
        tokio::fs::create_dir_all(&local_home).await?;
    }
    if let Err(error) = write_bashrc(&rcfile).await {
        if local_execution {
            if let Err(cleanup_error) = tokio::fs::remove_dir_all(&local_home).await {
                tracing::warn!(error = %cleanup_error, "Terminal home cleanup failed after setup failure");
            }
        }
        return Err(error);
    }
    let (pty, mut pty_rx) = match spawn_pty_session(
        &state.config,
        &workspace,
        &local_home,
        &rcfile,
        cols,
        rows,
    ) {
        Ok(session) => session,
        Err(error) => {
            if local_execution {
                if let Err(cleanup_error) = tokio::fs::remove_dir_all(&local_home).await {
                    tracing::warn!(error = %cleanup_error, "Could not clean up terminal home after spawn failure");
                }
            }
            if let Err(cleanup_error) = tokio::fs::remove_file(&rcfile).await {
                if cleanup_error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(error = %cleanup_error, "Terminal configuration cleanup failed after spawn failure");
                }
            }
            return Err(error);
        }
    };
    let (kill_tx, mut kill_rx) = oneshot::channel();
    state.terminal.register(key.clone(), kill_tx);
    drop(workspace_guard);

    let mut share_enabled = false;
    let idle_state = state.clone();
    let idle_key = key.clone();
    let idle_task = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let stale = if let Some(entry) = idle_state.terminal.sessions.get(&idle_key) {
                entry.last_activity.lock().await.elapsed() > IDLE_TIMEOUT
            } else {
                true
            };
            if stale {
                idle_state.terminal.request_stop(&idle_key).await;
                break;
            }
        }
    });

    let mut sync_interval = tokio::time::interval(WORKSPACE_SYNC_INTERVAL);
    let mut reported_conflicts = HashSet::new();
    let mut last_sync_error = None;
    loop {
        tokio::select! {
            _ = &mut kill_rx => break,
            _ = sync_interval.tick() => {
                let mut sync = workspace_sync.lock().await;
                let due = sync
                    .last_sync
                    .is_none_or(|last_sync| last_sync.elapsed() >= WORKSPACE_SYNC_INTERVAL);
                if !due {
                    continue;
                }
                sync.last_sync = Some(Instant::now());

                match sync_workspace_files(
                    &state,
                    project_id,
                    &workspace,
                    &mut sync.baseline,
                ).await {
                    Ok(conflicts) => {
                        last_sync_error = None;
                        let active_conflicts: HashSet<String> = conflicts.into_iter().collect();
                        for path in active_conflicts.difference(&reported_conflicts) {
                            let warning = format!(
                                "\r\n\x1b[33m[StellarIDE] {path:?} changed in the editor and terminal; resolve the conflict before continuing.\x1b[0m\r\n"
                            );
                            let _ = ws_tx.send(axum::extract::ws::Message::Binary(warning.into_bytes().into()));
                        }
                        reported_conflicts = active_conflicts;
                    }
                    Err(error) => {
                        let error = error.to_string();
                        tracing::error!(project_id = %project_id, error = %error, "Terminal workspace sync failed");
                        if last_sync_error.as_deref() != Some(error.as_str()) {
                            let warning = format!(
                                "\r\n\x1b[31m[StellarIDE] Could not sync terminal files: {error}\x1b[0m\r\n"
                            );
                            let _ = ws_tx.send(axum::extract::ws::Message::Binary(warning.into_bytes().into()));
                        }
                        last_sync_error = Some(error);
                    }
                }
            }
            chunk = pty_rx.recv() => {
                match chunk {
                    Some(bytes) => {
                        state.terminal.touch(&key).await;
                        if ws_tx.send(axum::extract::ws::Message::Binary(bytes.clone().into())).is_err() {
                            break;
                        }
                        if share_enabled {
                            use base64::{engine::general_purpose, Engine as _};
                            let msg = CollabMessage::TerminalOutput {
                                user_id,
                                user_name: user_name.clone(),
                                operation: "shell".into(),
                                data: general_purpose::STANDARD.encode(&bytes),
                            };
                            state.collab.broadcast_project(project_id, &msg);
                        }
                    }
                    None => break,
                }
            }
            msg = ws_rx.recv() => {
                match msg {
                    Some(axum::extract::ws::Message::Binary(data)) => {
                        state.terminal.touch(&key).await;
                        let mut writer = pty.writer.lock().await;
                        if writer.write_all(&data).is_err() {
                            break;
                        }
                        let _ = writer.flush();
                    }
                    Some(axum::extract::ws::Message::Text(text)) => {
                        state.terminal.touch(&key).await;
                        if let Ok(control) = serde_json::from_str::<TerminalControlMessage>(&text) {
                            match control {
                                TerminalControlMessage::Resize { cols, rows } => {
                                    let master = pty.resize.lock().await;
                                    let _ = master.resize(PtySize {
                                        rows,
                                        cols,
                                        pixel_width: 0,
                                        pixel_height: 0,
                                    });
                                }
                                TerminalControlMessage::Share { enabled } => {
                                    share_enabled = enabled;
                                }
                            }
                        }
                    }
                    Some(axum::extract::ws::Message::Close(_)) | None => break,
                    Some(axum::extract::ws::Message::Ping(p)) => {
                        let _ = ws_tx.send(axum::extract::ws::Message::Pong(p));
                    }
                    _ => {}
                }
            }
        }
    }

    idle_task.abort();
    let kill_result = {
        let mut child = pty._child.lock().await;
        match child.try_wait() {
            Ok(Some(_)) => Ok(()),
            Ok(None) => child.kill(),
            Err(error) => Err(error),
        }
    };
    if let Err(error) = kill_result {
        tracing::warn!(project_id = %project_id, error = %error, "Could not stop terminal shell");
    }
    drop(pty);

    let workspace_lock = state.terminal.workspace_lock(project_id);
    let _workspace_guard = workspace_lock.lock().await;
    if state.terminal.session_count_for_project(project_id) == 1 {
        let mut sync = workspace_sync.lock().await;
        let mut preserve_workspace = match sync_workspace_files(
            &state,
            project_id,
            &workspace,
            &mut sync.baseline,
        )
        .await
        {
            Ok(conflicts) => !conflicts.is_empty(),
            Err(error) => {
                tracing::error!(project_id = %project_id, error = %error, "Final terminal workspace sync failed");
                true
            }
        };
        if !preserve_workspace {
            if let Err(error) = tokio::fs::remove_dir_all(&workspace).await {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::error!(project_id = %project_id, error = %error, "Terminal workspace cleanup failed");
                    preserve_workspace = true;
                }
            }
        }
        if !preserve_workspace {
            state.terminal.clear_workspace_sync_state(project_id);
        }
    }
    if local_execution {
        if let Err(error) = tokio::fs::remove_dir_all(&local_home).await {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(error = %error, "Terminal home cleanup failed");
            }
        }
    }
    if let Err(error) = tokio::fs::remove_file(&rcfile).await {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(error = %error, "Terminal configuration cleanup failed");
        }
    }
    state.terminal.remove(&key).await;
    Ok(())
}

pub fn project_requires_cargo(project: &crate::models::project::Project) -> bool {
    project.github_owner.is_some()
        || project.github_repo.is_some()
        || project.github_subfolder.is_some()
}

#[cfg(test)]
mod tests {
    use super::{is_syncable_path, safe_workspace_path, sync_terminal_workspace, write_bashrc};
    use crate::models::project_file::ProjectFile;
    use std::path::Path;
    use std::process::Command;
    use uuid::Uuid;

    #[test]
    fn terminal_sync_excludes_private_and_generated_files() {
        for path in [
            ".env",
            ".env.production",
            ".config/stellar/identity.toml",
            ".cargo/credentials.toml",
            "target/debug/contract.wasm",
            "node_modules/package/index.js",
            "contract.wasm",
        ] {
            assert!(
                !is_syncable_path(Path::new(path)),
                "{path} should be excluded"
            );
        }
    }

    #[test]
    fn terminal_sync_includes_project_sources_and_env_examples() {
        for path in [
            "src/lib.rs",
            "Cargo.toml",
            "Cargo.lock",
            ".env.example",
            "scripts/deploy.sh",
        ] {
            assert!(
                is_syncable_path(Path::new(path)),
                "{path} should be included"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn workspace_sync_rejects_symlink_components() {
        use std::os::unix::fs::symlink;

        let workspace =
            std::env::temp_dir().join(format!("stellaride-terminal-{}", Uuid::new_v4()));
        tokio::fs::create_dir_all(&workspace).await.unwrap();
        let outside = std::env::temp_dir().join(format!("stellaride-sentinel-{}", Uuid::new_v4()));
        tokio::fs::create_dir_all(&outside).await.unwrap();
        symlink(&outside, workspace.join("link")).unwrap();

        assert!(safe_workspace_path(&workspace, "link/file.txt")
            .await
            .is_err());

        tokio::fs::remove_dir_all(workspace).await.unwrap();
        tokio::fs::remove_dir_all(outside).await.unwrap();
    }

    #[tokio::test]
    async fn terminal_workspace_does_not_copy_private_or_generated_files() {
        let project_id = Uuid::new_v4();
        let now = chrono::Utc::now();
        let files = [
            ".env",
            ".env.production",
            "target/build.txt",
            ".env.example",
        ]
        .into_iter()
        .map(|file_path| ProjectFile {
            id: Uuid::new_v4(),
            project_id,
            file_path: file_path.into(),
            content: "test value".into(),
            language: "plaintext".into(),
            github_sha: None,
            created_at: now,
            updated_at: now,
        })
        .collect::<Vec<_>>();

        let workspace = sync_terminal_workspace(project_id, &files, "22.0.5", false)
            .await
            .unwrap();

        assert!(!workspace.join(".env").exists());
        assert!(!workspace.join(".env.production").exists());
        assert!(!workspace.join("target/build.txt").exists());
        assert_eq!(
            tokio::fs::read_to_string(workspace.join(".env.example"))
                .await
                .unwrap(),
            "test value"
        );
        tokio::fs::remove_dir_all(workspace).await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn interactive_shell_rcfile_exposes_stellar_help() {
        let config_dir =
            std::env::temp_dir().join(format!("stellaride-terminal-{}", Uuid::new_v4()));
        tokio::fs::create_dir_all(&config_dir).await.unwrap();
        let rcfile = config_dir.join("shell.bashrc");
        write_bashrc(&rcfile).await.unwrap();

        let output = Command::new("bash")
            .arg("--noprofile")
            .arg("--rcfile")
            .arg(&rcfile)
            .arg("-i")
            .arg("-c")
            .arg("help")
            .env("TERM", "xterm-256color")
            .output()
            .unwrap();

        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("stellar contract invoke --help"));
        tokio::fs::remove_dir_all(config_dir).await.unwrap();
    }
}

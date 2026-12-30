use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Instant,
};

use anyhow::{anyhow, Context};
use serde::{Deserialize, Serialize};
use tokio::{
    fs,
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    time::timeout,
};
use uuid::Uuid;

use base64::{engine::general_purpose, Engine as _};
use crate::{config::Config, models::project_file::ProjectFile};

const MIN_CONTRACT_ID_LENGTH: usize = 20;
const MAX_CONSTRUCTOR_ARGS: usize = 32;
// The contract spec stores parameter names in at most 30 characters.
const MAX_CONSTRUCTOR_ARG_NAME_LENGTH: usize = 30;
const MAX_CONSTRUCTOR_ARG_VALUE_LENGTH: usize = 4096;

#[derive(Debug, Serialize)]
pub struct SorobanCommandResponse {
    pub operation: &'static str,
    pub status: String,
    pub message: String,
    pub logs: Vec<String>,
    pub success: bool,
    pub duration_ms: u128,
    pub wasm_artifact: Option<String>,
    pub wasm_base64: Option<String>,
    pub wasm_saved: bool,
    pub contract_id: Option<String>,
}

/// One `__constructor` argument, as text the Stellar CLI turns into the declared type.
#[derive(Debug, Clone, Deserialize)]
pub struct ConstructorArg {
    pub name: String,
    pub value: String,
}

#[derive(Debug)]
pub struct DeployRequest {
    pub wallet_address: String,
    pub network: Option<String>,
    pub secret_key: Option<String>,
    pub constructor_args: Vec<ConstructorArg>,
}

pub(crate) const NO_CARGO_MSG: &str = "No Cargo.toml found. Please select the folder containing your Soroban contract.";

pub type LineSink = Arc<dyn Fn(String) + Send + Sync>;

pub fn line_sink<F>(f: F) -> LineSink
where
    F: Fn(String) + Send + Sync + 'static,
{
    Arc::new(f)
}

pub async fn run_compile(
    project_id: Uuid,
    files: &[ProjectFile],
    config: &Config,
    require_cargo_toml: bool,
) -> anyhow::Result<SorobanCommandResponse> {
    let workspace = match write_workspace(project_id, files, &config.soroban_sdk_version, require_cargo_toml).await {
        Ok(w) => w,
        Err(err) if err.to_string().contains(NO_CARGO_MSG) => {
            return Ok(SorobanCommandResponse {
                operation: "compile",
                status: "failed".into(),
                message: NO_CARGO_MSG.into(),
                logs: vec![NO_CARGO_MSG.into()],
                success: false,
                duration_ms: 0,
                wasm_artifact: None,
                wasm_base64: None,
                wasm_saved: false,
                contract_id: None,
            });
        }
        Err(err) => return Err(err),
    };
    let start = Instant::now();
    let script = "rustup target add wasm32-unknown-unknown && cargo build --target wasm32-unknown-unknown --release";
    let result = execute_script(config, &workspace, script).await;

    match result {
        Ok(command) => {
            let wasm_artifact = find_wasm_artifact(&workspace).await;
            let wasm_base64 = if command.success {
                if let Some(ref p) = wasm_artifact {
                    fs::read(workspace.join(p)).await.ok()
                        .map(|b| general_purpose::STANDARD.encode(&b))
                } else { None }
            } else { None };
            cleanup_workspace(&workspace).await;
            let wasm_saved = wasm_base64.is_some();
            Ok(SorobanCommandResponse {
                operation: "compile",
                status: if command.success { "success" } else { "failed" }.into(),
                message: if command.success {
                    "Soroban contract compiled successfully".into()
                } else {
                    "Compile failed".into()
                },
                logs: command.logs,
                success: command.success,
                duration_ms: start.elapsed().as_millis(),
                wasm_artifact,
                wasm_base64,
                wasm_saved,
                contract_id: None,
            })
        }
        Err(err) => {
            cleanup_workspace(&workspace).await;
            Ok(SorobanCommandResponse {
                operation: "compile",
                status: "failed".into(),
                message: err.to_string(),
                logs: vec![format!("Compile error: {err}")],
                success: false,
                duration_ms: start.elapsed().as_millis(),
                wasm_artifact: None,
                wasm_base64: None,
                wasm_saved: false,
                contract_id: None,
            })
        }
    }
}

pub async fn run_tests(
    project_id: Uuid,
    files: &[ProjectFile],
    config: &Config,
    require_cargo_toml: bool,
) -> anyhow::Result<SorobanCommandResponse> {
    let workspace = match write_workspace(project_id, files, &config.soroban_sdk_version, require_cargo_toml).await {
        Ok(w) => w,
        Err(err) if err.to_string().contains(NO_CARGO_MSG) => {
            return Ok(SorobanCommandResponse {
                operation: "test",
                status: "failed".into(),
                message: NO_CARGO_MSG.into(),
                logs: vec![NO_CARGO_MSG.into()],
                success: false,
                duration_ms: 0,
                wasm_artifact: None,
                wasm_base64: None,
                wasm_saved: false,
                contract_id: None,
            });
        }
        Err(err) => return Err(err),
    };
    let start = Instant::now();
    let result = execute_script(config, &workspace, "cargo test -- --nocapture").await;
    cleanup_workspace(&workspace).await;

    match result {
        Ok(command) => Ok(SorobanCommandResponse {
            operation: "test",
            status: if command.success { "success" } else { "failed" }.into(),
            message: if command.success {
                "All tests passed".into()
            } else {
                "Some tests failed".into()
            },
            logs: command.logs,
            success: command.success,
            duration_ms: start.elapsed().as_millis(),
            wasm_artifact: None,
            wasm_base64: None,
            wasm_saved: false,
            contract_id: None,
        }),
        Err(err) => Ok(SorobanCommandResponse {
            operation: "test",
            status: "failed".into(),
            message: err.to_string(),
            logs: vec![format!("Test error: {err}")],
            success: false,
            duration_ms: start.elapsed().as_millis(),
            wasm_artifact: None,
            wasm_base64: None,
            wasm_saved: false,
            contract_id: None,
        }),
    }
}

pub async fn run_deploy(
    project_id: Uuid,
    files: &[ProjectFile],
    config: &Config,
    request: DeployRequest,
    require_cargo_toml: bool,
) -> anyhow::Result<SorobanCommandResponse> {
    let constructor_args = constructor_args_suffix(&request.constructor_args)?;
    let workspace = write_workspace(project_id, files, &config.soroban_sdk_version, require_cargo_toml).await?;
    let start = Instant::now();

    let network = request
        .network
        .unwrap_or_else(|| config.soroban_network.clone())
        .to_lowercase();

    let secret = match request.secret_key.as_deref().filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => match config.soroban_deploy_secret_key.as_deref() {
            Some(s) => s.to_string(),
            None => {
                cleanup_workspace(&workspace).await;
                return Ok(SorobanCommandResponse {
                    operation: "deploy",
                    status: "failed".into(),
                    message: "No secret key provided. Generate a wallet in the Deploy panel.".into(),
                    logs: vec![
                        format!("Wallet: {}", request.wallet_address),
                        "Tip: Complete Steps 1 and 2 in the Deploy panel first.".into(),
                    ],
                    success: false,
                    duration_ms: start.elapsed().as_millis(),
                    wasm_artifact: None,
                    wasm_base64: None,
                    wasm_saved: false,
                    contract_id: None,
                });
            }
        }
    };

    let cli_bin = {
        let p = config.soroban_cli_path.trim();
        if p.eq_ignore_ascii_case("soroban") { "stellar".to_string() } else { p.to_string() }
    };
    let rpc = &config.soroban_rpc_url;
    let passphrase = network_passphrase(&network);
    let net_flag = if network.eq_ignore_ascii_case("mainnet") { "mainnet" } else { "testnet" };
    // Use a unique ephemeral key name so parallel deploys don't collide
    let key_name = format!("sid_{}", Uuid::new_v4().simple());
    let deploy_script = format!(
        r#"set -e
mkdir -p /root/.config/stellar/identity
printf 'secret_key = "%s"\n' {secret_escaped} > /root/.config/stellar/identity/{key_name}.toml
WASM_PATH=$(find target -name '*.wasm' 2>/dev/null | head -n 1)
if [ -z "$WASM_PATH" ]; then
  rustup target add wasm32-unknown-unknown
  cargo build --target wasm32-unknown-unknown --release
  WASM_PATH=$(find target/wasm32-unknown-unknown/release -maxdepth 1 -name '*.wasm' | head -n 1)
fi
if [ -z "$WASM_PATH" ]; then echo 'No WASM artifact found' >&2; exit 1; fi
{cli_bin} contract deploy --wasm "$WASM_PATH" --source {key_name} --global --network {net_flag} --network-passphrase "{passphrase}"{constructor_args}
rm -f /root/.config/stellar/identity/{key_name}.toml"#,
        secret_escaped = shell_escape(&secret),
        key_name = key_name,
        cli_bin = cli_bin,
        net_flag = net_flag,
        passphrase = passphrase,
        constructor_args = constructor_args,
    );
    let result = execute_script(config, &workspace, &deploy_script).await;
    cleanup_workspace(&workspace).await;

    match result {
        Ok(command) => {
            let contract_id = command
                .logs
                .iter()
                .rev()
                .find_map(|line| parse_contract_id(line));
            Ok(SorobanCommandResponse {
                operation: "deploy",
                status: if command.success { "success" } else { "failed" }.into(),
                message: if command.success {
                    "Deployment finished".into()
                } else {
                    "Deployment failed".into()
                },
                logs: command.logs,
                success: command.success,
                duration_ms: start.elapsed().as_millis(),
                wasm_artifact: None,
                wasm_base64: None,
                wasm_saved: false,
                contract_id,
            })
        }
        Err(err) => Ok(SorobanCommandResponse {
            operation: "deploy",
            status: "failed".into(),
            message: err.to_string(),
            logs: vec![format!("Deploy error: {err}")],
            success: false,
            duration_ms: start.elapsed().as_millis(),
            wasm_artifact: None,
            wasm_base64: None,
            wasm_saved: false,
            contract_id: None,
        }),
    }
}

pub async fn run_audit(
    project_id: Uuid,
    files: &[ProjectFile],
    config: &Config,
    require_cargo_toml: bool,
) -> anyhow::Result<crate::services::scout_audit::AuditResult> {
    crate::services::scout_audit::run_scout_audit(
        project_id,
        files,
        config,
        require_cargo_toml,
        None,
    )
    .await
}

pub async fn run_audit_stream(
    project_id: Uuid,
    files: &[ProjectFile],
    config: &Config,
    require_cargo_toml: bool,
    on_line: LineSink,
) -> anyhow::Result<crate::services::scout_audit::AuditResult> {
    crate::services::scout_audit::run_scout_audit(
        project_id,
        files,
        config,
        require_cargo_toml,
        Some(on_line),
    )
    .await
}

struct CommandResult {
    success: bool,
    logs: Vec<String>,
}

async fn read_stream_lines<R>(
    reader: R,
    on_line: LineSink,
    logs: Arc<tokio::sync::Mutex<Vec<String>>>,
) where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.is_empty() {
            continue;
        }
        logs.lock().await.push(line.clone());
        on_line(line);
    }
}

async fn execute_script_streaming(
    config: &Config,
    workspace: &Path,
    script: &str,
    on_line: LineSink,
) -> anyhow::Result<i32> {
    let mut command = build_shell_command(config, workspace, script);
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let logs: Arc<tokio::sync::Mutex<Vec<String>>> = Arc::new(tokio::sync::Mutex::new(Vec::new()));

    let run = async {
        let mut child = command.spawn().context("Failed to spawn command")?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let mut tasks = Vec::new();
        if let Some(out) = stdout {
            let sink = on_line.clone();
            let logs = logs.clone();
            tasks.push(tokio::spawn(read_stream_lines(out, sink, logs)));
        }
        if let Some(err) = stderr {
            let sink = on_line.clone();
            let logs = logs.clone();
            tasks.push(tokio::spawn(read_stream_lines(err, sink, logs)));
        }

        for task in tasks {
            let _ = task.await;
        }

        let status = child.wait().await.context("Failed to wait for command")?;
        Ok(status.code().unwrap_or(-1))
    };

    timeout(
        std::time::Duration::from_secs(config.soroban_timeout_seconds),
        run,
    )
    .await
    .map_err(|_| {
        anyhow!(
            "Command timed out after {} seconds",
            config.soroban_timeout_seconds
        )
    })?
}

pub(crate) fn build_shell_command(config: &Config, workspace: &Path, script: &str) -> Command {
    if config.soroban_execution_mode.eq_ignore_ascii_case("local") {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(script);
        cmd.current_dir(workspace);
        cmd.env("PATH", "/usr/local/cargo/bin:/usr/local/bin:/usr/bin:/bin");
        cmd
    } else {
        let mount = format!("{}:/workspace", workspace.display());
        let mut cmd = Command::new("docker");
        cmd.arg("run")
            .arg("--rm")
            .arg("-v")
            .arg(mount)
            .arg("-w")
            .arg("/workspace")
            .arg(&config.soroban_docker_image)
            .arg("sh")
            .arg("-c")
            .arg(script);
        cmd
    }
}

async fn execute_script(
    config: &Config,
    workspace: &Path,
    script: &str,
) -> anyhow::Result<CommandResult> {
    let collected: Arc<tokio::sync::Mutex<Vec<String>>> = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let logs = collected.clone();
    let sink = line_sink(move |line| {
        if let Ok(mut guard) = logs.try_lock() {
            guard.push(line);
        }
    });

    let code = execute_script_streaming(config, workspace, script, sink).await?;
    let logs = collected.lock().await.clone();
    Ok(CommandResult {
        success: code == 0,
        logs,
    })
}

pub async fn run_compile_stream(
    project_id: Uuid,
    files: &[ProjectFile],
    config: &Config,
    require_cargo_toml: bool,
    on_line: LineSink,
) -> anyhow::Result<SorobanCommandResponse> {
    let workspace = match write_workspace(project_id, files, &config.soroban_sdk_version, require_cargo_toml).await {
        Ok(w) => w,
        Err(err) if err.to_string().contains(NO_CARGO_MSG) => {
            on_line(NO_CARGO_MSG.into());
            return Ok(SorobanCommandResponse {
                operation: "compile",
                status: "failed".into(),
                message: NO_CARGO_MSG.into(),
                logs: vec![NO_CARGO_MSG.into()],
                success: false,
                duration_ms: 0,
                wasm_artifact: None,
                wasm_base64: None,
                wasm_saved: false,
                contract_id: None,
            });
        }
        Err(err) => return Err(err),
    };

    let start = Instant::now();
    let script = "rustup target add wasm32-unknown-unknown && cargo build --target wasm32-unknown-unknown --release";
    let exit_code = execute_script_streaming(config, &workspace, script, on_line.clone()).await;

    match exit_code {
        Ok(code) => {
            let success = code == 0;
            let wasm_artifact = if success {
                find_wasm_artifact(&workspace).await
            } else {
                None
            };
            let wasm_base64 = if success {
                if let Some(ref p) = wasm_artifact {
                    fs::read(workspace.join(p))
                        .await
                        .ok()
                        .map(|b| general_purpose::STANDARD.encode(&b))
                } else {
                    None
                }
            } else {
                None
            };
            cleanup_workspace(&workspace).await;
            let wasm_saved = wasm_base64.is_some();
            if wasm_saved {
                on_line("   WASM saved — ready to deploy without recompiling ✓".into());
            }
            Ok(SorobanCommandResponse {
                operation: "compile",
                status: if success { "success" } else { "failed" }.into(),
                message: if success {
                    "Soroban contract compiled successfully".into()
                } else {
                    "Compile failed".into()
                },
                logs: vec![],
                success,
                duration_ms: start.elapsed().as_millis(),
                wasm_artifact,
                wasm_base64,
                wasm_saved,
                contract_id: None,
            })
        }
        Err(err) => {
            cleanup_workspace(&workspace).await;
            let msg = format!("Compile error: {err}");
            on_line(msg.clone());
            Ok(SorobanCommandResponse {
                operation: "compile",
                status: "failed".into(),
                message: err.to_string(),
                logs: vec![msg],
                success: false,
                duration_ms: start.elapsed().as_millis(),
                wasm_artifact: None,
                wasm_base64: None,
                wasm_saved: false,
                contract_id: None,
            })
        }
    }
}

pub async fn run_tests_stream(
    project_id: Uuid,
    files: &[ProjectFile],
    config: &Config,
    require_cargo_toml: bool,
    on_line: LineSink,
) -> anyhow::Result<SorobanCommandResponse> {
    let workspace = match write_workspace(project_id, files, &config.soroban_sdk_version, require_cargo_toml).await {
        Ok(w) => w,
        Err(err) if err.to_string().contains(NO_CARGO_MSG) => {
            on_line(NO_CARGO_MSG.into());
            return Ok(SorobanCommandResponse {
                operation: "test",
                status: "failed".into(),
                message: NO_CARGO_MSG.into(),
                logs: vec![NO_CARGO_MSG.into()],
                success: false,
                duration_ms: 0,
                wasm_artifact: None,
                wasm_base64: None,
                wasm_saved: false,
                contract_id: None,
            });
        }
        Err(err) => return Err(err),
    };

    let start = Instant::now();
    let exit_code =
        execute_script_streaming(config, &workspace, "cargo test -- --nocapture", on_line.clone()).await;
    cleanup_workspace(&workspace).await;

    match exit_code {
        Ok(code) => {
            let success = code == 0;
            Ok(SorobanCommandResponse {
                operation: "test",
                status: if success { "success" } else { "failed" }.into(),
                message: if success {
                    "All tests passed".into()
                } else {
                    "Some tests failed".into()
                },
                logs: vec![],
                success,
                duration_ms: start.elapsed().as_millis(),
                wasm_artifact: None,
                wasm_base64: None,
                wasm_saved: false,
                contract_id: None,
            })
        }
        Err(err) => {
            let msg = format!("Test error: {err}");
            on_line(msg.clone());
            Ok(SorobanCommandResponse {
                operation: "test",
                status: "failed".into(),
                message: err.to_string(),
                logs: vec![msg],
                success: false,
                duration_ms: start.elapsed().as_millis(),
                wasm_artifact: None,
                wasm_base64: None,
                wasm_saved: false,
                contract_id: None,
            })
        }
    }
}

pub async fn run_deploy_stream(
    project_id: Uuid,
    files: &[ProjectFile],
    config: &Config,
    request: DeployRequest,
    require_cargo_toml: bool,
    on_line: LineSink,
) -> anyhow::Result<SorobanCommandResponse> {
    let constructor_args = constructor_args_suffix(&request.constructor_args)?;
    let workspace = write_workspace(project_id, files, &config.soroban_sdk_version, require_cargo_toml).await?;
    let start = Instant::now();

    let network = request
        .network
        .unwrap_or_else(|| config.soroban_network.clone())
        .to_lowercase();

    let secret = match request.secret_key.as_deref().filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => match config.soroban_deploy_secret_key.as_deref() {
            Some(s) => s.to_string(),
            None => {
                cleanup_workspace(&workspace).await;
                let msg = "No secret key provided. Generate a wallet in the Deploy panel.".to_string();
                on_line(msg.clone());
                on_line("Tip: Complete Steps 1 and 2 in the Deploy panel first.".into());
                return Ok(SorobanCommandResponse {
                    operation: "deploy",
                    status: "failed".into(),
                    message: msg,
                    logs: vec![],
                    success: false,
                    duration_ms: start.elapsed().as_millis(),
                    wasm_artifact: None,
                    wasm_base64: None,
                    wasm_saved: false,
                    contract_id: None,
                });
            }
        }
    };

    on_line(format!("   Network: {network}"));
    on_line(format!(
        "   Wallet: {}...",
        request.wallet_address.chars().take(8).collect::<String>()
    ));
    for arg in &request.constructor_args {
        on_line(format!("   Constructor: {} = {}", arg.name, arg.value));
    }

    let cli_bin = {
        let p = config.soroban_cli_path.trim();
        if p.eq_ignore_ascii_case("soroban") {
            "stellar".to_string()
        } else {
            p.to_string()
        }
    };
    let passphrase = network_passphrase(&network);
    let net_flag = if network.eq_ignore_ascii_case("mainnet") {
        "mainnet"
    } else {
        "testnet"
    };
    let key_name = format!("sid_{}", Uuid::new_v4().simple());
    let deploy_script = format!(
        r#"set -e
mkdir -p /root/.config/stellar/identity
printf 'secret_key = "%s"\n' {secret_escaped} > /root/.config/stellar/identity/{key_name}.toml
WASM_PATH=$(find target -name '*.wasm' 2>/dev/null | head -n 1)
if [ -z "$WASM_PATH" ]; then
  rustup target add wasm32-unknown-unknown
  cargo build --target wasm32-unknown-unknown --release
  WASM_PATH=$(find target/wasm32-unknown-unknown/release -maxdepth 1 -name '*.wasm' | head -n 1)
fi
if [ -z "$WASM_PATH" ]; then echo 'No WASM artifact found' >&2; exit 1; fi
{cli_bin} contract deploy --wasm "$WASM_PATH" --source {key_name} --global --network {net_flag} --network-passphrase "{passphrase}"{constructor_args}
rm -f /root/.config/stellar/identity/{key_name}.toml"#,
        secret_escaped = shell_escape(&secret),
        key_name = key_name,
        cli_bin = cli_bin,
        net_flag = net_flag,
        passphrase = passphrase,
        constructor_args = constructor_args,
    );

    let collected: Arc<tokio::sync::Mutex<Vec<String>>> = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let collected_clone = collected.clone();
    let outer = on_line.clone();
    let sink = line_sink(move |line| {
        if let Ok(mut guard) = collected_clone.try_lock() {
            guard.push(line.clone());
        }
        outer(line);
    });

    let exit_code = execute_script_streaming(config, &workspace, &deploy_script, sink).await;
    cleanup_workspace(&workspace).await;
    let log_lines = collected.lock().await.clone();
    let contract_id = log_lines
        .iter()
        .rev()
        .find_map(|line| parse_contract_id(line));

    match exit_code {
        Ok(code) => {
            let success = code == 0;
            if let Some(ref id) = contract_id {
                on_line(format!("   Contract ID: {id}"));
            }
            Ok(SorobanCommandResponse {
                operation: "deploy",
                status: if success { "success" } else { "failed" }.into(),
                message: if success {
                    "Deployment finished".into()
                } else {
                    "Deployment failed".into()
                },
                logs: log_lines,
                success,
                duration_ms: start.elapsed().as_millis(),
                wasm_artifact: None,
                wasm_base64: None,
                wasm_saved: false,
                contract_id,
            })
        }
        Err(err) => {
            let msg = format!("Deploy error: {err}");
            on_line(msg.clone());
            Ok(SorobanCommandResponse {
                operation: "deploy",
                status: "failed".into(),
                message: err.to_string(),
                logs: vec![msg],
                success: false,
                duration_ms: start.elapsed().as_millis(),
                wasm_artifact: None,
                wasm_base64: None,
                wasm_saved: false,
                contract_id: None,
            })
        }
    }
}

pub(crate) async fn write_workspace(
    project_id: Uuid,
    files: &[ProjectFile],
    soroban_sdk_version: &str,
    require_cargo_toml: bool,
) -> anyhow::Result<PathBuf> {
    let root = std::env::temp_dir()
        .join("stellaride")
        .join(project_id.to_string())
        .join(Uuid::new_v4().to_string());
    fs::create_dir_all(&root).await?;

    let mut has_cargo_toml = false;
    let mut has_lib = false;

    for file in files {
        let safe_path = sanitize_relative_path(&file.file_path)
            .with_context(|| format!("Invalid file path {}", file.file_path))?;
        if safe_path == Path::new("Cargo.toml") {
            has_cargo_toml = true;
        }
        if safe_path == Path::new("src/lib.rs") || safe_path == Path::new("lib.rs") {
            has_lib = true;
        }

        let destination = root.join(&safe_path);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).await?;
        }
        // Skip wasm binaries — not needed for compile/test, used directly by deploy
        if safe_path.extension().map_or(false, |e| e == "wasm") {
            continue;
        }
        fs::write(destination, &file.content).await?;
    }

    if !has_cargo_toml {
        if require_cargo_toml {
            cleanup_workspace(&root).await;
            return Err(anyhow!(NO_CARGO_MSG));
        }
        fs::write(
            root.join("Cargo.toml"),
            default_cargo_toml_content(soroban_sdk_version),
        )
        .await?;
    }

    if !has_lib && !require_cargo_toml {
        fs::create_dir_all(root.join("src")).await?;
        fs::write(root.join("src/lib.rs"), default_contract_content()).await?;
    }

    Ok(root)
}

pub(crate) fn sanitize_relative_path(path: &str) -> anyhow::Result<PathBuf> {
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        return Err(anyhow!("absolute paths are not allowed"));
    }
    let mut clean = PathBuf::new();
    for component in candidate.components() {
        match component {
            std::path::Component::Normal(part) => clean.push(part),
            std::path::Component::CurDir => {}
            _ => return Err(anyhow!("path traversal is not allowed")),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(anyhow!("file path cannot be empty"));
    }
    Ok(clean)
}

pub(crate) fn default_cargo_toml_content(soroban_sdk_version: &str) -> String {
    format!(
        r#"[package]
name = "stellaride_contract"
version = "0.1.0"
edition = "2021"

[lib]
crate-type = ["cdylib"]

[dependencies]
soroban-sdk = "{soroban_sdk_version}"

[dev-dependencies]
soroban-sdk = {{ version = "{soroban_sdk_version}", features = ["testutils"] }}
"#
    )
}

pub(crate) fn default_contract_content() -> &'static str {
    r#"#![no_std]
use soroban_sdk::{contract, contractimpl, vec, Env, Symbol, symbol_short, Vec};

#[contract]
pub struct HelloContract;

#[contractimpl]
impl HelloContract {
    pub fn hello(env: Env, to: Symbol) -> Vec<Symbol> {
        vec![&env, symbol_short!("Hello"), to]
    }
}
"#
}

async fn find_wasm_artifact(workspace: &Path) -> Option<String> {
    let target = workspace.join("target/wasm32-unknown-unknown/release");
    let mut entries = fs::read_dir(target).await.ok()?;
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "wasm") {
            let relative = path.strip_prefix(workspace).ok()?;
            return Some(relative.display().to_string());
        }
    }
    None
}

fn split_output(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.to_string())
        .collect()
}

pub(crate) fn network_passphrase(network: &str) -> &'static str {
    if network.eq_ignore_ascii_case("mainnet") {
        "Public Global Stellar Network ; September 2015"
    } else {
        "Test SDF Network ; September 2015"
    }
}

fn parse_contract_id(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.starts_with("C") && trimmed.len() > MIN_CONTRACT_ID_LENGTH {
        return Some(trimmed.to_string());
    }
    trimmed
        .split_whitespace()
        .find(|token| token.starts_with('C') && token.len() > MIN_CONTRACT_ID_LENGTH)
        .map(|s| s.to_string())
}

fn shell_escape(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn is_constructor_arg_name(name: &str) -> bool {
    let mut chars = name.chars();
    let starts_like_an_identifier = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    starts_like_an_identifier
        && name.len() <= MAX_CONSTRUCTOR_ARG_NAME_LENGTH
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Builds the ` -- --name=value …` end of the `stellar contract deploy` command.
///
/// The text goes into a shell script, so a name must be a plain identifier and
/// each `--name=value` is quoted as one word. An argument can then never start
/// a command of its own or pass as another flag of the CLI.
pub(crate) fn constructor_args_suffix(args: &[ConstructorArg]) -> anyhow::Result<String> {
    if args.len() > MAX_CONSTRUCTOR_ARGS {
        return Err(anyhow!(
            "Too many constructor arguments: {} (the limit is {MAX_CONSTRUCTOR_ARGS})",
            args.len()
        ));
    }

    let mut seen = HashSet::new();
    let mut suffix = String::new();
    for arg in args {
        if !is_constructor_arg_name(&arg.name) {
            return Err(anyhow!(
                "Invalid constructor argument name {:?}: use letters, digits and underscores only",
                arg.name
            ));
        }
        if !seen.insert(arg.name.as_str()) {
            return Err(anyhow!("Constructor argument {:?} is given more than once", arg.name));
        }
        if arg.value.len() > MAX_CONSTRUCTOR_ARG_VALUE_LENGTH {
            return Err(anyhow!(
                "Constructor argument {:?} is too long (the limit is {MAX_CONSTRUCTOR_ARG_VALUE_LENGTH} bytes)",
                arg.name
            ));
        }
        if arg.value.chars().any(char::is_control) {
            return Err(anyhow!(
                "Constructor argument {:?} contains a control character such as a line break",
                arg.name
            ));
        }
        if suffix.is_empty() {
            suffix.push_str(" --");
        }
        suffix.push(' ');
        suffix.push_str(&shell_escape(&format!("--{}={}", arg.name, arg.value)));
    }
    Ok(suffix)
}

fn contract_cli_command(configured_path: &str) -> String {
    let trimmed = configured_path.trim();
    if trimmed.eq_ignore_ascii_case("soroban") {
        [
            "if command -v soroban >/dev/null 2>&1; then soroban;",
            "elif command -v stellar >/dev/null 2>&1; then stellar contract;",
            "else echo 'Missing Soroban CLI. Configure SOROBAN_DOCKER_IMAGE with Soroban tooling or set SOROBAN_CLI_PATH.' >&2; exit 1;",
            "fi",
        ]
        .join(" ")
    } else {
        shell_escape(trimmed)
    }
}

pub(crate) async fn cleanup_workspace(workspace: &Path) {
    if let Err(err) = fs::remove_dir_all(workspace).await {
        tracing::debug!(
            "Failed to clean temp workspace {}: {}",
            workspace.display(),
            err
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{constructor_args_suffix, contract_cli_command, sanitize_relative_path, ConstructorArg};

    fn arg(name: &str, value: &str) -> ConstructorArg {
        ConstructorArg {
            name: name.into(),
            value: value.into(),
        }
    }

    #[test]
    fn allows_nested_relative_paths() {
        let clean = sanitize_relative_path("src/lib.rs").unwrap();
        assert_eq!(clean.to_string_lossy(), "src/lib.rs");
    }

    #[test]
    fn rejects_parent_directory_escape() {
        assert!(sanitize_relative_path("../secret").is_err());
    }

    #[test]
    fn default_cli_command_supports_soroban_and_stellar() {
        let command = contract_cli_command("soroban");
        assert!(command.contains("command -v soroban"));
        assert!(command.contains("command -v stellar"));
    }

    #[test]
    fn no_constructor_args_leave_the_deploy_command_unchanged() {
        assert_eq!(constructor_args_suffix(&[]).unwrap(), "");
    }

    #[test]
    fn constructor_args_follow_a_double_dash() {
        let suffix = constructor_args_suffix(&[
            arg("admin", "GAAZI4TCR3TY5OJHCTJC2A4QSY6CJWJH5IAJTGKIN2ER7LBNVKOCCWN7"),
            arg("amount", "-100"),
        ])
        .unwrap();
        assert_eq!(
            suffix,
            " -- '--admin=GAAZI4TCR3TY5OJHCTJC2A4QSY6CJWJH5IAJTGKIN2ER7LBNVKOCCWN7' '--amount=-100'"
        );
    }

    #[test]
    fn constructor_arg_names_must_be_identifiers() {
        let long_name = "a".repeat(31);
        for name in [
            "",
            "1admin",
            "admin name",
            "admin;id",
            "admin-file-path",
            "--admin",
            "admin=1",
            "admin'",
            "$(id)",
            "ädmin",
            long_name.as_str(),
        ] {
            assert!(
                constructor_args_suffix(&[arg(name, "1")]).is_err(),
                "accepted the name {name:?}"
            );
        }
        assert!(constructor_args_suffix(&[arg("token_id", "1"), arg("_x9", "1")]).is_ok());
    }

    #[test]
    fn constructor_args_are_limited() {
        assert!(constructor_args_suffix(&[arg("admin", "1"), arg("admin", "2")]).is_err());
        assert!(constructor_args_suffix(&[arg("name", "line one\nline two")]).is_err());
        assert!(constructor_args_suffix(&[arg("name", "nul\0byte")]).is_err());
        assert!(constructor_args_suffix(&[arg("name", &"x".repeat(4097))]).is_err());
        assert!(constructor_args_suffix(&[arg("name", &"x".repeat(4096))]).is_ok());

        let many: Vec<ConstructorArg> = (0..33).map(|i| arg(&format!("a{i}"), "1")).collect();
        assert!(constructor_args_suffix(&many).is_err());
        assert!(constructor_args_suffix(&many[..32]).is_ok());
    }

    /// Runs the suffix through a real shell and checks that every argument
    /// arrives as exactly one word, with nothing executed along the way.
    #[cfg(unix)]
    #[test]
    fn constructor_arg_values_reach_the_cli_as_single_words() {
        let values = [
            "plain",
            "",
            "two words",
            "it's",
            "'; echo INJECTED; '",
            "\"; echo INJECTED; \"",
            "$(echo INJECTED)",
            "`echo INJECTED`",
            "a && echo INJECTED",
            "a | cat /etc/passwd",
            "> /tmp/stellaride_injected",
            "$HOME ${PATH} \\ * ? ~ # !",
            "--source other",
            "[\"GAAZI4TCR3TY5OJHCTJC2A4QSY6CJWJH5IAJTGKIN2ER7LBNVKOCCWN7\",\"x\"]",
        ];
        let args: Vec<ConstructorArg> = values
            .iter()
            .enumerate()
            .map(|(i, value)| arg(&format!("a{i}"), value))
            .collect();
        let suffix = constructor_args_suffix(&args).unwrap();

        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("printf '%s\\0'{suffix}"))
            .output()
            .expect("sh is available");
        assert!(output.status.success());

        let stdout = String::from_utf8(output.stdout).unwrap();
        let words: Vec<&str> = stdout.split_terminator('\0').collect();
        let mut expected = vec!["--".to_string()];
        expected.extend(
            values
                .iter()
                .enumerate()
                .map(|(i, value)| format!("--a{i}={value}")),
        );
        assert_eq!(words, expected);
        assert!(!std::path::Path::new("/tmp/stellaride_injected").exists());
    }
}

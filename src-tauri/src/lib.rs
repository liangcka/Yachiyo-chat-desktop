pub mod asset_files;
pub mod computer;
pub mod control_overlay;
pub mod crypto;
mod diagnostics;
pub mod gateway;
mod main_window;
pub mod mcp;
#[cfg(desktop)]
mod quick_entry;
#[cfg(desktop)]
mod run_notice;
pub mod server;
pub mod tools;
#[cfg(desktop)]
mod terminal;
pub mod types;

use crypto::keys::KeyStore;
use server::http::{generate_gateway_token, start_local_server_with_shared};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, State};
use tools::WorkspaceManager;

pub struct DesktopState {
    pub key_store: Arc<KeyStore>,
    pub workspace_manager: Arc<WorkspaceManager>,
    pub mcp_manager: Arc<mcp::McpManager>,
    pub http_client: reqwest::Client,
    pub server_port: AtomicU16,
    pub gateway_token: String,
    /// 界面内容搜索的序号：新的搜索开始后，仍在扫描的旧搜索据此停下
    pub search_sequence: Arc<AtomicU64>,
    /// 界面发起的 Git 提交，供中止耗时的提交钩子
    pub commits: tools::process::ProcessTable,
}

/// 桌面端 IPC 工具白名单：与前端 `executeDesktopAgentTool` 的实际调用点对齐
/// （@ 引用读取、终端面板手敲命令、Git 状态）。界面写入走带版本核对与备份的
/// `write_workspace_file`，不再经由 write_file。
/// webview 一旦被注入脚本劫持，也无法凭 IPC 触发未在白名单内的工具。
const IPC_TOOL_WHITELIST: [&str; 4] = [
    "read_file",
    "git_status",
    "git_diff",
    "run_command",
];

#[tauri::command]
fn get_server_port(state: State<DesktopState>) -> u16 {
    state.server_port.load(Ordering::SeqCst)
}

/// 本地 HTTP 网关的鉴权 token，由前端注入 `x-yachiyo-gateway-token` 请求头
#[tauri::command]
fn get_gateway_token(state: State<DesktopState>) -> String {
    state.gateway_token.clone()
}

#[tauri::command]
fn list_configured_keys(state: State<DesktopState>) -> Vec<String> {
    state.key_store.list_configured_providers()
}

#[tauri::command]
fn save_api_key(state: State<DesktopState>, provider: String, key: String) -> Result<(), String> {
    state.key_store.set_key(&provider, &key)
}

#[tauri::command]
fn delete_api_key(state: State<DesktopState>, provider: String) -> Result<(), String> {
    state.key_store.delete_key(&provider)
}

#[tauri::command]
fn get_workspace_root(state: State<DesktopState>) -> Option<String> {
    state
        .workspace_manager
        .get_workspace_root()
        .map(|p| tools::display_path(&p))
}

/// 原生切换项目：校验目录并返回规范路径，界面以返回值作为项目身份；空路径表示关闭项目
#[tauri::command]
fn set_workspace_root(state: State<DesktopState>, path: String) -> Result<Option<String>, String> {
    if path.trim().is_empty() {
        state.workspace_manager.clear_workspace_root();
        Ok(None)
    } else {
        let canonical = state.workspace_manager.set_workspace_root(PathBuf::from(path))?;
        Ok(Some(tools::display_path(&canonical)))
    }
}

/// 界面操作显式携带工作区：编辑器标签、审阅与终端各自属于某个项目，不随界面当前项目漂移
fn ipc_workspace(workspace: Option<&str>) -> Result<Option<PathBuf>, String> {
    workspace.filter(|path| !path.trim().is_empty()).map(tools::resolve_workspace_dir).transpose()
}

#[tauri::command]
async fn execute_agent_tool(
    state: State<'_, DesktopState>,
    name: String,
    arguments: serde_json::Value,
    workspace: Option<String>,
) -> Result<String, String> {
    if !IPC_TOOL_WHITELIST.contains(&name.as_str()) {
        return Err(format!(
            "工具 '{}' 不在桌面端界面工具白名单内，请通过 Agent 对话流程调用。",
            name
        ));
    }
    let root = ipc_workspace(workspace.as_deref())?;
    let _lease = if tools::tool_risk(&name) == Some(tools::ToolRisk::Write) {
        root.as_deref().map(|root| state.workspace_manager.acquire_workspace(root)).transpose()?
    } else { None };
    tools::execute_tool_with_context(
        &name,
        &tools::ui_tool_arguments(&name, arguments),
        root.as_deref(),
        &state.http_client,
        None,
        tools::ToolAuthorization::HumanInitiated,
    )
    .await
}

fn required_workspace(workspace: &str) -> Result<PathBuf, String> {
    tools::resolve_workspace_dir(workspace)
}

/// 界面读取文件：返回完整原文、版本摘要与编码信息，编辑器与审阅以此为底稿
#[tauri::command]
async fn read_workspace_file(workspace: String, path: String) -> Result<tools::versioned::TextView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = required_workspace(&workspace)?;
        Ok(tools::versioned::text_view(&tools::versioned::read_snapshot(&root, &path)?))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 界面写入文件：当前版本必须与 expected_digest 一致，覆盖前备份原内容；运行进行中时拒绝
#[tauri::command]
async fn write_workspace_file(
    state: State<'_, DesktopState>,
    workspace: String,
    path: String,
    content: String,
    expected_digest: Option<String>,
    bom: Option<bool>,
) -> Result<Option<String>, String> {
    let root = required_workspace(&workspace)?;
    let lease = state.workspace_manager.acquire_workspace(&root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lease = lease;
        let current = tools::versioned::text_view(&tools::versioned::read_snapshot(&root, &path)?);
        if current.present && !current.lossless {
            return Err("该文件不是 UTF-8 文本，保存会改变编码，已拒绝写入。".to_string());
        }
        let bytes = tools::versioned::encode_text(&content, bom.unwrap_or(current.bom));
        tools::versioned::write_checked(
            &root,
            &gateway::agent::checkpoint::default_storage_base(),
            &path,
            Some(&bytes),
            expected_digest.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 某次运行改动的文件及当前状态（本次改动 / 已处理 / 已撤销 / 冲突）
#[tauri::command]
async fn list_run_changes(workspace: String, run_id: String) -> Result<Vec<gateway::agent::changes::RunFileChange>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = required_workspace(&workspace)?;
        gateway::agent::changes::run_changes(&root, &gateway::agent::checkpoint::default_storage_base(), &run_id)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn read_run_change(workspace: String, run_id: String, path: String) -> Result<gateway::agent::changes::RunChangeContent, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = required_workspace(&workspace)?;
        gateway::agent::changes::run_change_content(&root, &gateway::agent::checkpoint::default_storage_base(), &run_id, &path)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 撤销运行对某个文件的改动（整体或按所选块合并后的内容）
#[tauri::command]
async fn revert_run_change(
    state: State<'_, DesktopState>,
    workspace: String,
    run_id: String,
    path: String,
    content: Option<String>,
    expected_digest: Option<String>,
) -> Result<gateway::agent::changes::RunFileChange, String> {
    let root = required_workspace(&workspace)?;
    let lease = state.workspace_manager.acquire_workspace(&root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lease = lease;
        gateway::agent::changes::revert_run_change(
            &root,
            &gateway::agent::checkpoint::default_storage_base(),
            &run_id,
            &path,
            content.as_deref(),
            expected_digest.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunChangeItem {
    path: String,
    expected_digest: Option<String>,
}

/// 整体撤销运行对多个文件的改动：先核对全部版本，再按“修改 → 删除 → 新增”的顺序恢复
#[tauri::command]
async fn revert_run_changes(
    state: State<'_, DesktopState>,
    workspace: String,
    run_id: String,
    items: Vec<RunChangeItem>,
) -> Result<Vec<gateway::agent::changes::RunFileChange>, String> {
    let root = required_workspace(&workspace)?;
    let lease = state.workspace_manager.acquire_workspace(&root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lease = lease;
        let items: Vec<(String, Option<String>)> = items.into_iter().map(|item| (item.path, item.expected_digest)).collect();
        gateway::agent::changes::revert_run_changes(&root, &gateway::agent::checkpoint::default_storage_base(), &run_id, &items)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn keep_run_change(
    state: State<'_, DesktopState>,
    workspace: String,
    run_id: String,
    path: String,
    expected_digest: Option<String>,
) -> Result<gateway::agent::changes::RunFileChange, String> {
    let root = required_workspace(&workspace)?;
    let lease = state.workspace_manager.acquire_workspace(&root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lease = lease;
        gateway::agent::changes::keep_run_change(&root, &gateway::agent::checkpoint::default_storage_base(), &run_id, &path, expected_digest.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 撤销之后反悔：恢复为运行写入的版本
#[tauri::command]
async fn restore_run_change(
    state: State<'_, DesktopState>,
    workspace: String,
    run_id: String,
    path: String,
    expected_digest: Option<String>,
) -> Result<gateway::agent::changes::RunFileChange, String> {
    let root = required_workspace(&workspace)?;
    let lease = state.workspace_manager.acquire_workspace(&root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lease = lease;
        gateway::agent::changes::restore_agent_version(&root, &gateway::agent::checkpoint::default_storage_base(), &run_id, &path, expected_digest.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 界面覆盖写入前保存的备份（按时间倒序）
#[tauri::command]
async fn list_file_backups(workspace: String, path: String) -> Result<Vec<tools::versioned::BackupEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = required_workspace(&workspace)?;
        let path = tools::versioned::normalize_relative(&root, &path)?;
        Ok(tools::versioned::BackupStore::open(&root, &gateway::agent::checkpoint::default_storage_base())?.list(&path))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 用备份恢复文件；同样核对当前版本，恢复前的内容也会再备份一次
#[tauri::command]
async fn restore_file_backup(
    state: State<'_, DesktopState>,
    workspace: String,
    path: String,
    backup_id: String,
    expected_digest: Option<String>,
) -> Result<Option<String>, String> {
    let root = required_workspace(&workspace)?;
    let lease = state.workspace_manager.acquire_workspace(&root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lease = lease;
        let storage = gateway::agent::checkpoint::default_storage_base();
        let path = tools::versioned::normalize_relative(&root, &path)?;
        let (entry, bytes) = tools::versioned::BackupStore::open(&root, &storage)?.read(&backup_id)?;
        if entry.path != path {
            return Err("备份不属于该文件".to_string());
        }
        tools::versioned::write_checked(&root, &storage, &path, Some(&bytes), expected_digest.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_checkpoints(workspace: String) -> Result<Vec<gateway::agent::checkpoint::Checkpoint>, String> {
    tauri::async_runtime::spawn_blocking(move || gateway::agent::checkpoint::CheckpointStore::list(std::path::Path::new(&workspace)))
        .await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn restore_checkpoint(state: State<'_, DesktopState>, workspace: String, id: String) -> Result<(), String> {
    let root = PathBuf::from(workspace);
    let lease = state.workspace_manager.acquire_workspace(&root)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lease = lease;
        gateway::agent::checkpoint::CheckpointStore::restore(&root, &id)
    }).await.map_err(|e| e.to_string())?
}

/// UI 文件树懒加载：结构化目录条目（仅前端调用，不进 agent 工具 schema）
#[tauri::command]
fn list_workspace_entries(
    workspace: Option<String>,
    path: Option<String>,
) -> Result<Vec<tools::fs::WorkspaceEntry>, String> {
    let Some(root) = ipc_workspace(workspace.as_deref())? else {
        return Ok(Vec::new());
    };
    tools::fs::list_workspace_entries(path.as_deref().unwrap_or("."), &root)
}

/// 快速模糊检索工作区文件（用于 @ 引用智能补全浮层）
#[tauri::command]
fn search_workspace_files(
    workspace: Option<String>,
    query: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<String>, String> {
    let Some(root) = ipc_workspace(workspace.as_deref())? else {
        return Ok(Vec::new());
    };
    tools::fs::search_workspace_files(query.as_deref(), limit, &root)
}


/// 工作区文件清单，命令面板据此在界面侧即时筛选
#[tauri::command]
async fn list_workspace_files(workspace: String) -> Result<tools::search::WorkspaceFileList, String> {
    tauri::async_runtime::spawn_blocking(move || tools::search::list_files(&required_workspace(&workspace)?))
        .await
        .map_err(|e| e.to_string())?
}

/// 搜索工作区内容，结果逐批推给界面；再次调用会中止上一次搜索，空查询只用于中止
#[tauri::command]
async fn search_workspace_content(
    state: State<'_, DesktopState>,
    workspace: String,
    query: tools::search::ContentQuery,
    on_files: tauri::ipc::Channel<Vec<tools::search::ContentFile>>,
) -> Result<tools::search::ContentSummary, String> {
    let current = state.search_sequence.clone();
    let sequence = current.fetch_add(1, Ordering::SeqCst) + 1;
    tauri::async_runtime::spawn_blocking(move || {
        let root = required_workspace(&workspace)?;
        let cancelled = || current.load(Ordering::SeqCst) != sequence;
        tools::search::search_content(&query, &root, &cancelled, &mut |files| {
            // 面板已关闭时发送失败，不影响扫描收尾
            let _ = on_files.send(files);
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_git_state(workspace: String) -> Result<tools::repository::RepositoryState, String> {
    tools::repository::state(&required_workspace(&workspace)?).await
}

#[tauri::command]
async fn get_git_line_counts(workspace: String) -> Result<Vec<tools::repository::FileLines>, String> {
    tools::repository::line_counts(&required_workspace(&workspace)?).await
}

/// 文件在 HEAD 或暂存区里的内容，差异视图以它为原文
#[tauri::command]
async fn read_git_version(workspace: String, path: String, staged: bool) -> Result<tools::versioned::TextView, String> {
    tools::repository::read_version(&required_workspace(&workspace)?, &path, staged).await
}

#[tauri::command]
async fn list_git_commits(workspace: String, limit: usize) -> Result<Vec<tools::repository::CommitSummary>, String> {
    tools::repository::recent_commits(&required_workspace(&workspace)?, limit.clamp(1, 100)).await
}

#[tauri::command]
async fn read_commit_material(
    workspace: String,
    selection: tools::repository::Selection,
    hidden: Vec<String>,
) -> Result<tools::repository::CommitMaterial, String> {
    tools::repository::commit_material(&required_workspace(&workspace)?, &selection, &hidden).await
}

/// 提交选中的内容；独占工作区，Agent 正在写文件时拒绝
#[tauri::command]
async fn commit_git(
    state: State<'_, DesktopState>,
    workspace: String,
    selection: tools::repository::Selection,
    message: String,
    id: String,
) -> Result<tools::repository::CommitOutcome, String> {
    // 网络盘上核对路径就可能要几秒，先登记，这段时间里的中止才不会落空
    let call = state.commits.prepare(&id, "git commit", std::path::Path::new(&workspace));
    let root = required_workspace(&workspace)?;
    let _lease = state.workspace_manager.acquire_workspace(&root)?;
    tools::repository::commit(&root, &selection, &message, &call).await
}

#[tauri::command]
fn cancel_git_commit(state: State<DesktopState>, id: String) -> bool {
    state.commits.stop_call(&id)
}

/// 原生系统文件夹选择器（对标 "Open workspace" 对话框）
#[tauri::command]
async fn pick_folder(title: Option<String>) -> Result<Option<String>, String> {
    let mut dialog = rfd::AsyncFileDialog::new();
    if let Some(t) = title.as_deref() {
        dialog = dialog.set_title(t);
    }
    let res = dialog.pick_folder().await;
    Ok(res.map(|h| h.path().to_string_lossy().to_string()))
}

/// 最小化当前窗口
#[tauri::command]
fn minimize_window(window: tauri::Window) -> Result<(), String> {
    window.minimize().map_err(|e| e.to_string())
}

/// 切换窗口最大化 / 还原状态
#[tauri::command]
fn toggle_maximize_window(window: tauri::Window) -> Result<(), String> {
    let is_max = window.is_maximized().map_err(|e| e.to_string())?;
    if is_max {
        window.unmaximize().map_err(|e| e.to_string())
    } else {
        window.maximize().map_err(|e| e.to_string())
    }
}

/// 查询当前窗口是否处于最大化状态
#[tauri::command]
fn is_window_maximized(window: tauri::Window) -> Result<bool, String> {
    window.is_maximized().map_err(|e| e.to_string())
}

/// 把拖入的文件或消息里引用的本地视频加入 asset 协议 scope，只返回成功放行的普通文件
#[tauri::command]
fn allow_asset_files(app: tauri::AppHandle, paths: Vec<String>) -> Vec<asset_files::AssetFile> {
    let scope = app.asset_protocol_scope();
    paths
        .iter()
        .filter_map(|path| asset_files::inspect_asset_file(path))
        .filter(|file| scope.allow_file(&file.path).is_ok())
        .collect()
}

/// 在系统默认外部独立浏览器中打开指定链接（避免在 IDE 内置视图或应用内打开）
#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let parsed = url::Url::parse(&url).map_err(|e| format!("Invalid URL: {e}"))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err("Only http and https schemes are permitted".into());
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        // 用解析后重新序列化的 URL 拼命令行：双引号已被百分号编码，无法闭合引号注入额外命令
        std::process::Command::new("cmd")
            .raw_arg(format!("/c start \"\" \"{}\"", parsed.as_str()))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Failed to open system browser: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&url)
            .spawn()
            .map_err(|e| format!("Failed to open system browser: {e}"))?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(&url)
            .spawn()
            .map_err(|e| format!("Failed to open system browser: {e}"))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        Err("Unsupported operating system".into())
    }
}

/// GitHub Releases 最新正式版接口（不含草稿与预发布）
const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/liangcka/Yachiyo-chat-desktop/releases/latest";

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateInfo {
    current_version: String,
    latest_tag: Option<String>,
    release_url: Option<String>,
}

/// 查询当前版本与 GitHub 最新正式版；版本比较交给前端，网络失败直接返回错误由前端静默处理
#[tauri::command]
async fn check_for_update(
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
) -> Result<UpdateInfo, String> {
    let current_version = app.package_info().version.to_string();
    let response = state
        .http_client
        .get(LATEST_RELEASE_API)
        .header(reqwest::header::USER_AGENT, "yachiyo-desktop")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    // 仓库尚无正式版时接口返回 404，视为“已是最新”
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(UpdateInfo { current_version, latest_tag: None, release_url: None });
    }
    let body: serde_json::Value = response
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    Ok(UpdateInfo {
        current_version,
        latest_tag: body["tag_name"].as_str().map(str::to_string),
        release_url: body["html_url"].as_str().map(str::to_string),
    })
}

#[tauri::command]
fn list_mcp_servers(state: State<DesktopState>) -> Vec<mcp::McpServerConfig> {
    state.mcp_manager.list_servers()
}

#[tauri::command]
fn get_mcp_server(state: State<DesktopState>, id: String) -> Option<mcp::McpServerConfig> {
    state.mcp_manager.get_server(&id)
}

#[tauri::command]
async fn save_mcp_server(
    state: State<'_, DesktopState>,
    config: mcp::McpServerConfig,
) -> Result<(), String> {
    let id = config.id.clone();
    let enabled = config.enabled;
    state.mcp_manager.save_server(config)?;
    if enabled {
        state.mcp_manager.warmup_server(&id);
    }
    Ok(())
}

#[tauri::command]
async fn delete_mcp_server(state: State<'_, DesktopState>, id: String) -> Result<(), String> {
    state.mcp_manager.delete_server(&id)
}

#[tauri::command]
async fn toggle_mcp_server(
    state: State<'_, DesktopState>,
    id: String,
    enabled: bool,
) -> Result<(), String> {
    state.mcp_manager.toggle_server(&id, enabled)?;
    if enabled {
        state.mcp_manager.warmup_server(&id);
    }
    Ok(())
}

#[tauri::command]
async fn test_mcp_server(
    state: State<'_, DesktopState>,
    config: mcp::McpServerConfig,
) -> Result<Vec<mcp::McpTool>, String> {
    state.mcp_manager.test_server_connection(&config).await
}

#[tauri::command]
async fn get_mcp_server_status(
    state: State<'_, DesktopState>,
    id: String,
) -> Result<mcp::McpServerStatus, String> {
    state.mcp_manager.get_server_status(&id).await
}

#[tauri::command]
async fn list_mcp_server_statuses(
    state: State<'_, DesktopState>,
) -> Result<Vec<mcp::McpServerStatus>, String> {
    Ok(state.mcp_manager.list_server_statuses())
}

#[tauri::command]
async fn reconnect_mcp_server(
    state: State<'_, DesktopState>,
    id: String,
) -> Result<mcp::McpServerStatus, String> {
    state.mcp_manager.reconnect_server(&id).await
}

#[tauri::command]
async fn refresh_mcp_server_tools(
    state: State<'_, DesktopState>,
    id: String,
) -> Result<mcp::McpServerStatus, String> {
    state.mcp_manager.refresh_server_tools(&id).await
}

#[tauri::command]
async fn import_claude_mcp_config(
    state: State<'_, DesktopState>,
    json: String,
) -> Result<usize, String> {
    let count = state.mcp_manager.import_claude_config(&json)?;
    state.mcp_manager.warmup_enabled_servers();
    Ok(count)
}

#[tauri::command]
fn export_claude_mcp_config(state: State<DesktopState>) -> Result<String, String> {
    state.mcp_manager.export_claude_config()
}

#[derive(serde::Serialize)]
struct ComputerControlState {
    supported: bool,
    enabled: bool,
    reason: Option<String>,
}

#[tauri::command]
fn get_computer_control_state(state: State<DesktopState>) -> ComputerControlState {
    ComputerControlState {
        supported: computer::is_supported(),
        enabled: state.mcp_manager.computer_control_enabled(),
        reason: computer::availability().err(),
    }
}

#[tauri::command]
fn set_computer_control_enabled(state: State<DesktopState>, enabled: bool) -> Result<(), String> {
    state.mcp_manager.set_computer_control_enabled(enabled)
}

fn restrict_window_commands(
    handler: impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    move |invoke| {
        // 未声明应用 ACL 的现有命令默认对同源窗口可见，浮窗只需要三项专用命令。
        #[cfg(desktop)]
        {
            let webview = invoke.message.webview();
            let label = webview.label();
            if label != "main" && invoke.message.command().starts_with("terminal_") {
                invoke.resolver.reject("终端仅限主窗口使用。");
                return true;
            }
            if label == quick_entry::WINDOW
                && !matches!(
                    invoke.message.command(),
                    "get_quick_entry_context" | "hide_quick_entry" | "submit_quick_entry"
                )
            {
                invoke.resolver.reject("浮窗命令不可用。");
                return true;
            }
            if label == control_overlay::OVERLAY_LABEL
                && invoke.message.command() != "get_control_overlay_state"
            {
                invoke.resolver.reject("控制遮罩窗口命令不可用。");
                return true;
            }
            if label == control_overlay::HUD_LABEL
                && !matches!(
                    invoke.message.command(),
                    "get_control_overlay_state"
                        | "control_hud_emergency_stop"
                        | "control_hud_resume"
                        | "control_hud_abort"
                        | "toggle_computer_control_session_auto"
                )
            {
                invoke.resolver.reject("控制悬浮条命令不可用。");
                return true;
            }
        }
        handler(invoke)
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    diagnostics::install();

    let key_store = Arc::new(KeyStore::new());
    let workspace_manager = Arc::new(WorkspaceManager::new(None));
    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .unwrap_or_default();

    let mcp_manager = Arc::new(mcp::McpManager::new(None, http_client.clone()));

    // token 在构建状态前同步生成，避免前端在网关就绪前来取不到凭据的竞态
    let gateway_token = generate_gateway_token();

    let desktop_state = DesktopState {
        key_store: Arc::clone(&key_store),
        workspace_manager: Arc::clone(&workspace_manager),
        mcp_manager: Arc::clone(&mcp_manager),
        http_client,
        server_port: AtomicU16::new(28888),
        gateway_token: gateway_token.clone(),
        search_sequence: Arc::default(),
        commits: tools::process::ProcessTable::new(),
    };

    let ks_for_server = Arc::clone(&key_store);
    let wm_for_server = Arc::clone(&workspace_manager);
    let mcp_for_server = Arc::clone(&mcp_manager);
    let mcp_for_warmup = Arc::clone(&mcp_manager);

    let builder = tauri::Builder::default();
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_notification::init())
        .manage(terminal::Terminals::default())
        .manage(quick_entry::QuickEntry::default())
        .on_window_event(quick_entry::window_event);
    let builder = builder
        .manage(main_window::ExitGuard::default())
        .on_window_event(main_window::window_event);
    builder
        .plugin(diagnostics::logger())
        // 应用内更新：安装包签名由发布流程生成，公钥写在 tauri.conf.json
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        // 记住主窗口位置与尺寸；全屏控制遮罩与控制 HUD 窗口每次按需显示，不参与记忆
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_denylist(&["control_overlay", "control_hud", "quick_entry"])
                .build(),
        )
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            main_window::show(app);
        }))
        .manage(desktop_state)
        .manage(control_overlay::ControlOverlayState::default())
        .setup(move |app| {
            log::info!(target: "yachiyo_diagnostics", "desktop.started");
            // 上次若在电脑控制中途被强制结束，系统光标会停留在空白状态，启动时先恢复
            computer::recover_system_cursor();
            let shared_approvals = Arc::new(gateway::agent::permission::ApprovalRegistry::with_storage(
                crypto::keys::dirs_storage_path().join("agent-approvals.json"),
            ));
            let shared_run_records = ks_for_server.storage_dir().join("run-records");
            let shared_runs = Arc::new(gateway::agent::run_registry::RunRegistry::with_records(
                shared_run_records,
            ));
            app.state::<control_overlay::ControlOverlayState>()
                .bind_runtime(Arc::clone(&shared_runs), Arc::clone(&shared_approvals));
            control_overlay::setup_overlay_observer(app.handle());
            // 同步完成端口绑定再进入事件循环：前端经 get_server_port 拼网关地址，
            // 若异步绑定尚未完成，端口漂移（28888 被占用）时首批请求会打到错误端口
            match tauri::async_runtime::block_on(start_local_server_with_shared(
                ks_for_server,
                wm_for_server,
                mcp_for_server,
                shared_approvals,
                shared_runs,
                gateway_token,
                28888,
                app.asset_resolver(),
            )) {
                Ok((port, _handle)) => {
                    let state = app.state::<DesktopState>();
                    state.server_port.store(port, Ordering::SeqCst);
                    log::info!(target: "yachiyo_diagnostics", "gateway.ready port={port}");
                }
                Err(e) => {
                    eprintln!("Failed to start local HTTP server: {}", e);
                    log::error!(target: "yachiyo_diagnostics", "gateway.start_failed");
                }
            }

            // 非阻塞预热已启用的外部 MCP 服务连接池，避免首轮对话等待冷启动
            tauri::async_runtime::spawn(async move {
                mcp_for_warmup.warmup_enabled_servers();
            });

            // 系统托盘菜单
            let quit_i = MenuItem::with_id(app, "quit", "退出 Yachiyo Chat", true, None::<&str>)?;
            let show_i = MenuItem::with_id(app, "show", "显示窗口", true, None::<&str>)?;
            #[cfg(desktop)]
            let quick_i = MenuItem::with_id(app, "quick_entry", "快速提问", true, None::<&str>)?;
            #[cfg(desktop)]
            let menu = Menu::with_items(app, &[&show_i, &quick_i, &quit_i])?;
            #[cfg(not(desktop))]
            let menu = Menu::with_items(app, &[&show_i, &quit_i])?;

            let _tray = TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "quit" => main_window::request_exit(app),
                    "show" => {
                        main_window::show(app);
                    }
                    #[cfg(desktop)]
                    "quick_entry" => {
                        let _ = quick_entry::toggle(app);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        main_window::show(tray.app_handle());
                    }
                })
                .build(app)?;

            #[cfg(desktop)]
            {
                quick_entry::setup(app.handle());
                run_notice::setup(app.handle())?;
            }
            Ok(())
        })
        .invoke_handler(restrict_window_commands(tauri::generate_handler![
            #[cfg(desktop)]
            terminal::terminal_shells,
            #[cfg(desktop)]
            terminal::terminal_list,
            #[cfg(desktop)]
            terminal::terminal_open,
            #[cfg(desktop)]
            terminal::terminal_attach,
            #[cfg(desktop)]
            terminal::terminal_ack,
            #[cfg(desktop)]
            terminal::terminal_write,
            #[cfg(desktop)]
            terminal::terminal_resize,
            #[cfg(desktop)]
            terminal::terminal_close,
            #[cfg(desktop)]
            run_notice::notify_run,
            #[cfg(desktop)]
            quick_entry::get_quick_entry_status,
            #[cfg(desktop)]
            quick_entry::set_quick_entry_preferences,
            #[cfg(desktop)]
            quick_entry::open_quick_entry,
            #[cfg(desktop)]
            quick_entry::get_quick_entry_context,
            #[cfg(desktop)]
            quick_entry::hide_quick_entry,
            #[cfg(desktop)]
            quick_entry::submit_quick_entry,
            #[cfg(desktop)]
            quick_entry::take_quick_entry,
            #[cfg(desktop)]
            quick_entry::finish_quick_entry,
            diagnostics::preview_desktop_diagnostics,
            diagnostics::export_desktop_diagnostics,
            diagnostics::record_desktop_render_failure,
            get_server_port,
            get_gateway_token,
            list_configured_keys,
            save_api_key,
            delete_api_key,
            get_workspace_root,
            set_workspace_root,
            execute_agent_tool,
            read_workspace_file,
            write_workspace_file,
            list_run_changes,
            read_run_change,
            revert_run_change,
            revert_run_changes,
            keep_run_change,
            restore_run_change,
            list_file_backups,
            restore_file_backup,
            list_checkpoints,
            restore_checkpoint,
            list_workspace_entries,
            get_git_state,
            get_git_line_counts,
            read_git_version,
            list_git_commits,
            read_commit_material,
            commit_git,
            cancel_git_commit,
            pick_folder,
            main_window::exit_app,
            main_window::set_exit_guard,
            open_external_url,
            check_for_update,
            minimize_window,
            toggle_maximize_window,
            is_window_maximized,
            allow_asset_files,
            search_workspace_files,
            list_workspace_files,
            search_workspace_content,
            list_mcp_servers,
            get_mcp_server,
            save_mcp_server,
            delete_mcp_server,
            toggle_mcp_server,
            test_mcp_server,
            get_mcp_server_status,
            list_mcp_server_statuses,
            reconnect_mcp_server,
            refresh_mcp_server_tools,
            import_claude_mcp_config,
            export_claude_mcp_config,
            get_computer_control_state,
            set_computer_control_enabled,
            control_overlay::show_control_overlay,
            control_overlay::hide_control_overlay,
            control_overlay::get_control_overlay_state,
            control_overlay::control_hud_emergency_stop,
            control_overlay::control_hud_resume,
            control_overlay::control_hud_abort,
            control_overlay::toggle_computer_control_session_auto,
        ]))
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            // 托盘退出等路径不会经过遮罩的隐藏流程，退出前确保系统光标已恢复并清理全部 MCP 子进程
            if let tauri::RunEvent::Exit = event {
                #[cfg(desktop)]
                app.state::<terminal::Terminals>().shutdown();
                computer::restore_system_cursor();
                let mcp = Arc::clone(&app.state::<DesktopState>().mcp_manager);
                let _ = tauri::async_runtime::block_on(async move {
                    tokio::time::timeout(
                        std::time::Duration::from_millis(1200),
                        mcp.shutdown_all(),
                    )
                    .await
                });
                app.state::<DesktopState>().mcp_manager.shutdown_all_sync();
            }
        });
}

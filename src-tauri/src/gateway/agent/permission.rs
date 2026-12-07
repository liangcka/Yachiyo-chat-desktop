use crate::crypto::keys::{open_local_blob, seal_local_blob};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::oneshot;

const DEFAULT_SESSION_ID: &str = "__default__";
const MAX_APPROVAL_SCOPES: usize = 65_536;
const MAX_SUMMARY_CHARS: usize = 240;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalChoice {
    Once,
    Session,
    #[serde(alias = "workspace_always")]
    Always,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalScope {
    /// 仅批准当前这一次工具调用
    Once,
    /// 纯内存会话级批准（按 conversation_id 隔离，重启清空，绝不落盘）
    Session,
    /// 显式永久记住规则（持久化到 agent-approvals.json，可在设置中撤销）
    Persistent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApprovalDecision {
    pub approved: bool,
    pub scope: ApprovalScope,
}

impl ApprovalDecision {
    pub fn once(approved: bool) -> Self {
        Self {
            approved,
            scope: ApprovalScope::Once,
        }
    }

    pub fn session() -> Self {
        Self {
            approved: true,
            scope: ApprovalScope::Session,
        }
    }

    pub fn persistent() -> Self {
        Self {
            approved: true,
            scope: ApprovalScope::Persistent,
        }
    }

    pub fn deny() -> Self {
        Self {
            approved: false,
            scope: ApprovalScope::Once,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedApprovalRule {
    /// 规则指纹（64 位 SHA-256 hex），同时作为单条撤销接口的唯一标识符
    pub id: String,
    pub tool_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    pub summary: String,
    pub created_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRuleMeta {
    pub tool_name: String,
    pub workspace: Option<String>,
    pub summary: String,
}

impl ApprovalRuleMeta {
    pub fn from_tool(
        name: &str,
        args: &serde_json::Value,
        workspace: Option<&Path>,
    ) -> Self {
        let raw_summary = match name {
            "run_command" => args
                .get("command")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or_default()
                .to_string(),
            "write_file" | "edit_file" | "read_file" | "list_directory" => args
                .get("path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or_default()
                .to_string(),
            _ => serde_json::to_string(args).unwrap_or_default(),
        };
        Self {
            tool_name: name.to_string(),
            workspace: workspace.map(crate::tools::display_path),
            summary: truncate_chars(&raw_summary, MAX_SUMMARY_CHARS),
        }
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_string(),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Default, Clone)]
struct PersistentApprovals {
    scopes: HashSet<String>,
    rules: HashMap<String, PersistedApprovalRule>,
}

/// 全局批准注册表：SSE 流内发起 permission_request，POST /api/agent/approval 回填决定
#[derive(Default)]
pub struct ApprovalRegistry {
    pending: Mutex<HashMap<String, oneshot::Sender<ApprovalDecision>>>,
    /// 纯内存态的会话作用域授权：按 conversation_id 隔离，重启后自动失效
    session_scopes: Mutex<HashMap<String, HashSet<String>>>,
    /// 持久化永久规则作用域：显式选择“永久记住”时才落盘
    persistent: Mutex<PersistentApprovals>,
    storage_path: Option<PathBuf>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct StoredApprovals {
    version: u32,
    scopes: HashSet<String>,
    /// 使用当前用户 DPAPI/AES 密钥密封的规则明细；磁盘 JSON 中不出现明文命令或路径
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rules_sealed: Option<String>,
}

fn scope_digest(key: &str) -> String {
    format!("{:x}", Sha256::digest(key.as_bytes()))
}

pub fn is_valid_scope_digest(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn session_bucket(session_id: Option<&str>) -> &str {
    session_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(DEFAULT_SESSION_ID)
}

fn seal_rules(rules: &HashMap<String, PersistedApprovalRule>) -> Result<Option<String>, String> {
    if rules.is_empty() {
        return Ok(None);
    }
    let list: Vec<&PersistedApprovalRule> = rules.values().collect();
    let json_bytes = serde_json::to_vec(&list).map_err(|e| e.to_string())?;
    let sealed = seal_local_blob(&json_bytes)?;
    Ok(Some(base64::engine::general_purpose::STANDARD.encode(sealed)))
}

fn open_rules(
    sealed_b64: Option<&str>,
    valid_scopes: &HashSet<String>,
) -> HashMap<String, PersistedApprovalRule> {
    let Some(b64) = sealed_b64 else {
        return HashMap::new();
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) else {
        return HashMap::new();
    };
    let Some(plaintext) = open_local_blob(&bytes) else {
        return HashMap::new();
    };
    let Ok(list) = serde_json::from_slice::<Vec<PersistedApprovalRule>>(&plaintext) else {
        return HashMap::new();
    };
    list.into_iter()
        .filter(|rule| valid_scopes.contains(&rule.id))
        .map(|rule| (rule.id.clone(), rule))
        .collect()
}

fn reject_link(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            #[cfg(windows)]
            let linked = {
                use std::os::windows::fs::MetadataExt;
                metadata.file_attributes() & 0x400 != 0
            };
            #[cfg(not(windows))]
            let linked = metadata.file_type().is_symlink();
            if linked {
                Err("授权配置不得为符号链接".to_string())
            } else {
                Ok(())
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

impl ApprovalRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_storage(path: PathBuf) -> Self {
        let persistent = (|| -> Result<PersistentApprovals, String> {
            let parent = path.parent().ok_or("授权存储路径无效")?;
            reject_link(parent)?;
            reject_link(&path)?;
            if !path.exists() {
                return Ok(PersistentApprovals::default());
            }
            if std::fs::metadata(&path).map_err(|e| e.to_string())?.len() > 8 * 1024 * 1024 {
                return Err("授权配置过大".to_string());
            }
            let data: StoredApprovals =
                serde_json::from_slice(&std::fs::read(&path).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            if !matches!(data.version, 1 | 2)
                || data.scopes.len() > MAX_APPROVAL_SCOPES
                || data.scopes.iter().any(|scope| !is_valid_scope_digest(scope))
            {
                return Err("授权配置格式无效".to_string());
            }
            let rules = open_rules(data.rules_sealed.as_deref(), &data.scopes);
            Ok(PersistentApprovals {
                scopes: data.scopes,
                rules,
            })
        })()
        .unwrap_or_else(|error| {
            tracing::warn!("读取持久授权失败，改为逐次确认: {}", error);
            PersistentApprovals::default()
        });
        Self {
            persistent: Mutex::new(persistent),
            storage_path: Some(path),
            ..Self::default()
        }
    }

    pub fn register(&self, request_id: &str) -> oneshot::Receiver<ApprovalDecision> {
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap()
            .insert(request_id.to_string(), tx);
        rx
    }

    /// 送达决定；返回 false 表示 requestId 未知或已被消费（超时/取消）
    pub fn resolve(&self, request_id: &str, decision: ApprovalDecision) -> bool {
        match self.pending.lock().unwrap().remove(request_id) {
            Some(tx) => tx.send(decision).is_ok(),
            None => false,
        }
    }

    pub fn cancel(&self, request_id: &str) {
        self.pending.lock().unwrap().remove(request_id);
    }

    /// 检查规则是否已写入永久授权（不含仅本次进程的 session_scopes）
    pub fn is_allowed(&self, key: &str) -> bool {
        self.persistent
            .lock()
            .unwrap()
            .scopes
            .contains(&scope_digest(key))
    }

    /// 检查规则在指定会话或永久授权中是否已放行
    pub fn is_allowed_for(&self, session_id: Option<&str>, key: &str) -> bool {
        let digest = scope_digest(key);
        if self.persistent.lock().unwrap().scopes.contains(&digest) {
            return true;
        }
        let bucket = session_bucket(session_id);
        self.session_scopes
            .lock()
            .unwrap()
            .get(bucket)
            .is_some_and(|set| set.contains(&digest))
    }

    /// 仅在当前进程内存中记录会话级授权，绝不持久化到磁盘
    pub fn remember_session(&self, session_id: Option<&str>, key: &str) -> Result<(), String> {
        let digest = scope_digest(key);
        let bucket = session_bucket(session_id).to_string();
        let mut sessions = self.session_scopes.lock().unwrap();
        let total: usize = sessions.values().map(HashSet::len).sum();
        let already_present = sessions.get(&bucket).is_some_and(|set| set.contains(&digest));
        if !already_present && total >= MAX_APPROVAL_SCOPES {
            return Err("会话授权数量超过限制".to_string());
        }
        sessions.entry(bucket).or_default().insert(digest);
        Ok(())
    }

    /// 清除指定会话内的临时自动放行授权（如人工手动切换回「每步确认」）
    pub fn forget_session(&self, session_id: Option<&str>, key: &str) {
        let digest = scope_digest(key);
        let bucket = session_bucket(session_id);
        let mut sessions = self.session_scopes.lock().unwrap();
        if let Some(set) = sessions.get_mut(bucket) {
            set.remove(&digest);
            if set.is_empty() {
                sessions.remove(bucket);
            }
        }
    }

    /// 显式永久记住规则并持久化到磁盘（未配置存储路径时退化为仅注册表内存永久集合）
    pub fn remember_persistent(
        &self,
        key: String,
        meta: Option<ApprovalRuleMeta>,
    ) -> Result<(), String> {
        let digest = scope_digest(&key);
        let mut persistent = self.persistent.lock().unwrap();
        let mut next = persistent.clone();
        next.scopes.insert(digest.clone());
        if next.scopes.len() > MAX_APPROVAL_SCOPES {
            return Err("长期授权数量超过限制".to_string());
        }
        if let Some(meta) = meta {
            next.rules.insert(
                digest.clone(),
                PersistedApprovalRule {
                    id: digest,
                    tool_name: meta.tool_name,
                    workspace: meta.workspace,
                    summary: meta.summary,
                    created_at: now_ms(),
                },
            );
        }
        self.persist_state(&next)?;
        *persistent = next;
        Ok(())
    }

    /// 兼容旧调用点：永久记住授权指纹（不写入明细，仅哈希）
    pub fn remember(&self, key: String) -> Result<(), String> {
        self.remember_persistent(key, None)
    }

    /// 列出所有已持久化的永久授权规则（不含会话内存临时授权）
    pub fn list_persistent_rules(&self) -> Vec<PersistedApprovalRule> {
        let persistent = self.persistent.lock().unwrap();
        let mut rules: Vec<PersistedApprovalRule> = persistent
            .scopes
            .iter()
            .map(|digest| {
                persistent.rules.get(digest).cloned().unwrap_or_else(|| {
                    PersistedApprovalRule {
                        id: digest.clone(),
                        tool_name: "legacy".to_string(),
                        workspace: None,
                        summary: format!("SHA-256 {}…", &digest[..12]),
                        created_at: 0,
                    }
                })
            })
            .collect();
        rules.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| a.id.cmp(&b.id)));
        rules
    }

    /// 撤销单条永久授权规则；返回 false 表示该规则不存在
    pub fn revoke_persistent(&self, id: &str) -> Result<bool, String> {
        if !is_valid_scope_digest(id) {
            return Err("授权规则标识无效".to_string());
        }
        let normalized = id.to_ascii_lowercase();
        let mut persistent = self.persistent.lock().unwrap();
        if !persistent.scopes.contains(&normalized) {
            return Ok(false);
        }
        let mut next = persistent.clone();
        next.scopes.remove(&normalized);
        next.rules.remove(&normalized);
        self.persist_state(&next)?;
        *persistent = next;
        Ok(true)
    }

    /// 清空所有已持久化的永久授权规则，返回清除数量
    pub fn clear_persistent(&self) -> Result<usize, String> {
        let mut persistent = self.persistent.lock().unwrap();
        let count = persistent.scopes.len();
        if count == 0 {
            return Ok(0);
        }
        let next = PersistentApprovals::default();
        self.persist_state(&next)?;
        *persistent = next;
        Ok(count)
    }

    fn persist_state(&self, state: &PersistentApprovals) -> Result<(), String> {
        let Some(path) = &self.storage_path else {
            return Ok(());
        };
        let parent = path.parent().ok_or("授权存储路径无效")?;
        reject_link(parent)?;
        reject_link(path)?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let rules_sealed = seal_rules(&state.rules)?;
        let version = if rules_sealed.is_some() { 2 } else { 1 };
        let payload = serde_json::to_vec(&StoredApprovals {
            version,
            scopes: state.scopes.clone(),
            rules_sealed,
        })
        .map_err(|e| e.to_string())?;
        let temporary = parent.join(format!("agent-approvals-{:016x}.tmp", rand::random::<u64>()));
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|e| e.to_string())?;
        let result = (|| {
            file.write_all(&payload).map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())
        })();
        drop(file);
        if let Err(error) =
            result.and_then(|_| std::fs::rename(&temporary, path).map_err(|e| e.to_string()))
        {
            let _ = std::fs::remove_file(temporary);
            return Err(error);
        }
        Ok(())
    }
}

/// shell 只记忆完整命令；前缀或首个词元无法约束重定向、拼接和参数中的副作用。
pub fn approval_key(
    name: &str,
    args: &serde_json::Value,
    workspace: Option<&Path>,
) -> Result<String, String> {
    let root = crate::tools::working_root(workspace)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let category = match name {
        "run_command" => format!(
            "command:{}",
            args.get("command")
                .and_then(|v| v.as_str())
                .ok_or("缺少命令")?
                .trim()
        ),
        "write_file" | "edit_file" => {
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or("缺少文件路径")?;
            // 无项目写入的根随目标而定，批准范围必须与执行时解析出的目标一致
            let write_root = crate::tools::file_write_root(path, workspace)?;
            let target = crate::tools::fs::resolve_tool_path(path, &write_root)?;
            format!("file:{}", target.to_string_lossy())
        }
        "read_file" if workspace.is_none() => {
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or("缺少文件路径")?;
            let target = crate::tools::fs::resolve_unbound_read_path(path)?;
            let parent = target.parent().unwrap_or(&target);
            format!("directory:{}", parent.to_string_lossy())
        }
        "list_directory" if workspace.is_none() => {
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or("缺少目录路径")?;
            let target = crate::tools::fs::resolve_unbound_read_path(path)?;
            format!("directory:{}", target.to_string_lossy())
        }
        _ => format!("tool:{}:{}", name, args),
    };
    Ok(format!("{}\n{}", root.to_string_lossy(), category))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remember_and_forget_session_scope() {
        let registry = ApprovalRegistry::default();
        assert!(!registry.is_allowed_for(Some("conv-1"), "computer:session:medium"));
        registry
            .remember_session(Some("conv-1"), "computer:session:medium")
            .expect("记录会话授权失败");
        assert!(registry.is_allowed_for(Some("conv-1"), "computer:session:medium"));
        assert!(!registry.is_allowed_for(Some("conv-2"), "computer:session:medium"));

        registry.forget_session(Some("conv-1"), "computer:session:medium");
        assert!(!registry.is_allowed_for(Some("conv-1"), "computer:session:medium"));
    }
}

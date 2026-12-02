use crate::tools::fs::resolve_tool_path;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// 运行改动账本在检查点存储中的子目录
pub(crate) const RUN_LEDGER_DIR: &str = "runs";
/// 界面覆盖写入前的备份目录
pub(crate) const UI_BACKUP_DIR: &str = "ui-backups";
/// 内容寻址（CAS）对象存储子目录
pub(crate) const BLOB_DIR: &str = "blobs";
pub(crate) const MAX_FILES: usize = 20_000;
const MAX_BYTES: u64 = 256 * 1024 * 1024;
/// 单个文件的快照上限：超限文件（二进制资源、大型数据包）记录告警跳过，不阻断编辑
pub(crate) const MAX_SNAPSHOT_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// 目录遍历的硬性保护上限，防止极端未排除目录拖死扫描
const INVENTORY_SCAN_CAP: usize = 100_000;
/// 同一工作区检查点（含 CAS 对象）总容量 LRU 上限（默认 1 GiB）与最多保留条数
pub(crate) const DEFAULT_MAX_STORAGE_BYTES: u64 = 1024 * 1024 * 1024;
pub(crate) const DEFAULT_MAX_CHECKPOINTS: usize = 64;
const EXCLUDED_DIRS: &[&str] = &[
    ".git",
    ".yachiyo",
    "node_modules",
    "target",
    "dist",
    "build",
    "coverage",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Checkpoint {
    pub id: String,
    pub created_at: u64,
    pub turn: u32,
    pub run_id: String,
}

#[derive(Serialize, Deserialize)]
struct SnapshotFile {
    path: String,
    bytes: u64,
    digest: String,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u32,
    workspace: String,
    checkpoint: Checkpoint,
    files: Vec<SnapshotFile>,
    directories: Vec<String>,
    /// 单次快照超过条目或体积预算时为 true；恢复时仅还原已记录文件，不删除未纳入的文件
    #[serde(default)]
    partial: bool,
    /// 因体积超限或类型不支持被跳过的原工作区路径，防止恢复时被当作新建文件删除
    #[serde(default)]
    skipped_paths: Vec<String>,
    #[serde(default)]
    warnings: Vec<String>,
}

pub struct CheckpointStore {
    workspace_root: PathBuf,
    storage_base: PathBuf,
    run_id: String,
    entries: Vec<Checkpoint>,
    max_storage_bytes: u64,
    max_checkpoints: usize,
    last_warnings: Vec<String>,
}

pub(crate) fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

pub(crate) fn canonical_workspace(root: &Path) -> Result<PathBuf, String> {
    let canonical = root
        .canonicalize()
        .map_err(|e| format!("工作区不可用: {e}"))?;
    if !canonical.is_dir() {
        return Err("工作区不是目录".to_string());
    }
    Ok(canonical)
}

pub(crate) fn default_storage_base() -> PathBuf {
    crate::crypto::keys::dirs_storage_path().join("checkpoints")
}

fn canonical_storage_base(base: &Path) -> Result<PathBuf, String> {
    let absolute = if base.is_absolute() {
        base.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(base)
    };
    let mut missing = Vec::new();
    let mut ancestor = absolute.as_path();
    while !ancestor.exists() {
        if let Ok(metadata) = fs::symlink_metadata(ancestor) {
            if is_link(&metadata) {
                return Err("检查点存储路径不得包含链接".to_string());
            }
        }
        missing.push(
            ancestor
                .file_name()
                .ok_or("检查点存储路径无效")?
                .to_os_string(),
        );
        ancestor = ancestor.parent().ok_or("检查点存储路径无效")?;
    }
    for component in ancestor.ancestors() {
        let metadata = fs::symlink_metadata(component).map_err(|e| e.to_string())?;
        if is_link(&metadata) || !metadata.is_dir() {
            return Err("检查点存储路径不得包含链接或普通文件".to_string());
        }
    }
    let mut canonical = ancestor.canonicalize().map_err(|e| e.to_string())?;
    for component in missing.into_iter().rev() {
        canonical.push(component);
    }
    Ok(canonical)
}

pub(crate) fn is_private_storage_path(path: &Path) -> bool {
    canonical_storage_base(&default_storage_base())
        .map(|base| path.starts_with(base))
        .unwrap_or(false)
}

pub(crate) fn storage_root(root: &Path, base: &Path, create: bool) -> Result<PathBuf, String> {
    let base = canonical_storage_base(base)?;
    if base.starts_with(root) || root.starts_with(&base) {
        return Err("工作区与检查点存储范围重叠，请选择更具体的项目目录。".to_string());
    }
    if create {
        fs::create_dir_all(&base).map_err(|e| format!("创建检查点目录失败: {e}"))?;
    }
    let path = base.join(digest(root.to_string_lossy().as_bytes()));
    match fs::symlink_metadata(&path) {
        Ok(metadata) if is_link(&metadata) || !metadata.is_dir() => {
            return Err("检查点存储路径不得为链接或普通文件".to_string())
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if create {
                fs::create_dir(&path).map_err(|e| format!("创建检查点目录失败: {e}"))?;
            }
        }
        Err(error) => return Err(error.to_string()),
    }
    Ok(path)
}

pub(crate) fn relative_string(path: &Path, root: &Path) -> Result<String, String> {
    path.strip_prefix(root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .map_err(|_| "检查点文件越出工作区".to_string())
}

pub(crate) fn excluded(name: &std::ffi::OsStr) -> bool {
    EXCLUDED_DIRS
        .iter()
        .any(|excluded| name.to_string_lossy().eq_ignore_ascii_case(excluded))
}

fn snapshot_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let path = Path::new(relative);
    if relative.is_empty()
        || path.is_absolute()
        || relative.contains('\\')
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)) || excluded(part.as_os_str()))
    {
        return Err("检查点清单包含无效文件路径".to_string());
    }
    #[cfg(windows)]
    if relative
        .split('/')
        .any(|component| component.contains(':') || component.ends_with(['.', ' ']))
    {
        return Err("检查点清单包含无效 Windows 文件路径".to_string());
    }
    resolve_tool_path(relative, root)
}

fn path_key(path: &str) -> String {
    #[cfg(windows)]
    {
        path.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        path.to_string()
    }
}

struct InventoryCandidate {
    full_path: PathBuf,
    relative: String,
    bytes: u64,
}

struct InventoryResult {
    files: Vec<PathBuf>,
    directories: Vec<String>,
    partial: bool,
    skipped_paths: Vec<String>,
    warnings: Vec<String>,
}

fn ensure_real_dir(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !is_link(&meta) && meta.is_dir() => Ok(()),
        Ok(_) => Err("检查点存储路径不得为链接或普通文件".to_string()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(path).map_err(|e| format!("创建检查点目录失败: {e}"))?;
            let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
            if is_link(&meta) || !meta.is_dir() {
                return Err("检查点存储路径不得为链接或普通文件".to_string());
            }
            Ok(())
        }
        Err(err) => Err(err.to_string()),
    }
}

fn format_sample_list(samples: &[String]) -> String {
    if samples.is_empty() {
        String::new()
    } else {
        format!("（如 {}）", samples.join("、"))
    }
}

fn collect_ancestor_dirs(paths: &[String], set: &mut HashSet<String>, ordered: &mut Vec<String>) {
    for rel in paths {
        let mut cur = rel.as_str();
        while let Some((parent, _)) = cur.rsplit_once('/') {
            if !set.insert(path_key(parent)) {
                break;
            }
            ordered.push(parent.to_string());
            cur = parent;
        }
    }
}

fn inventory(root: &Path) -> Result<InventoryResult, String> {
    let mut candidates: Vec<InventoryCandidate> = Vec::new();
    let mut all_directories: Vec<String> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    let mut total_candidate_bytes = 0_u64;

    let mut symlink_count = 0usize;
    let mut symlink_samples: Vec<String> = Vec::new();
    let mut oversized_count = 0usize;
    let mut oversized_samples: Vec<String> = Vec::new();
    let mut special_count = 0usize;
    let mut skipped_paths: Vec<String> = Vec::new();
    let mut walk_capped = false;

    while let Some(directory) = stack.pop() {
        for entry in fs::read_dir(&directory).map_err(|e| format!("读取工作区失败: {e}"))? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            if excluded(&entry.file_name()) {
                continue;
            }
            let metadata = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
            let rel = relative_string(&path, root)?;
            if is_link(&metadata) {
                symlink_count += 1;
                if symlink_samples.len() < 5 {
                    symlink_samples.push(rel);
                }
                continue;
            }
            if metadata.is_dir() {
                all_directories.push(rel);
                stack.push(path);
            } else if metadata.is_file() {
                let len = metadata.len();
                if len > MAX_SNAPSHOT_FILE_BYTES {
                    oversized_count += 1;
                    if oversized_samples.len() < 5 {
                        oversized_samples.push(rel.clone());
                    }
                    if skipped_paths.len() < MAX_FILES {
                        skipped_paths.push(rel);
                    }
                    continue;
                }
                total_candidate_bytes = total_candidate_bytes.saturating_add(len);
                candidates.push(InventoryCandidate {
                    full_path: path,
                    relative: rel,
                    bytes: len,
                });
            } else {
                special_count += 1;
                if skipped_paths.len() < MAX_FILES {
                    skipped_paths.push(rel);
                }
                continue;
            }
            if candidates.len() + all_directories.len() >= INVENTORY_SCAN_CAP {
                walk_capped = true;
                break;
            }
        }
        if walk_capped {
            break;
        }
    }

    let mut partial = walk_capped;
    let (files, directories) = if !walk_capped
        && total_candidate_bytes <= MAX_BYTES
        && candidates.len() + all_directories.len() <= MAX_FILES
    {
        candidates.sort_by(|a, b| a.full_path.cmp(&b.full_path));
        all_directories.sort();
        (
            candidates.into_iter().map(|c| c.full_path).collect(),
            all_directories,
        )
    } else {
        partial = true;
        // 超出单次预算时优先保留体积较小的源码/配置文件，大资源目录降级跳过而不锁死写入
        candidates.sort_by(|a, b| a.bytes.cmp(&b.bytes).then_with(|| a.relative.cmp(&b.relative)));

        let mut dir_set: HashSet<String> = HashSet::new();
        let mut selected_dirs: Vec<String> = Vec::new();
        let mut selected_files: Vec<PathBuf> = Vec::new();
        let mut selected_rels: Vec<String> = Vec::new();
        let mut acc_bytes = 0_u64;

        for cand in candidates {
            if acc_bytes.saturating_add(cand.bytes) > MAX_BYTES {
                continue;
            }
            // 计算该文件引入的新增祖先目录数，保证清单总数始终不超过 MAX_FILES
            let mut missing_ancestors = 0usize;
            let mut cur = cand.relative.as_str();
            while let Some((parent, _)) = cur.rsplit_once('/') {
                if dir_set.contains(&path_key(parent)) {
                    break;
                }
                missing_ancestors += 1;
                cur = parent;
            }
            if selected_files.len() + selected_dirs.len() + 1 + missing_ancestors > MAX_FILES {
                break;
            }
            acc_bytes += cand.bytes;
            collect_ancestor_dirs(std::slice::from_ref(&cand.relative), &mut dir_set, &mut selected_dirs);
            selected_files.push(cand.full_path);
            selected_rels.push(cand.relative);
        }

        // 若仍有空间，补入原有目录项（按路径深度由浅入深，保证父目录先于子目录）
        all_directories.sort_by_key(|d| (d.matches('/').count(), d.len()));
        for dir in all_directories {
            if selected_files.len() + selected_dirs.len() >= MAX_FILES {
                break;
            }
            let parent_ok = dir
                .rsplit_once('/')
                .is_none_or(|(parent, _)| dir_set.contains(&path_key(parent)));
            if parent_ok && dir_set.insert(path_key(&dir)) {
                selected_dirs.push(dir);
            }
        }
        let _ = selected_rels;
        selected_files.sort();
        selected_dirs.sort();
        (selected_files, selected_dirs)
    };

    let mut warnings = Vec::new();
    if symlink_count > 0 {
        warnings.push(format!(
            "检查点已跳过 {symlink_count} 个符号链接/目录联接{}，不会阻断或跟随外部路径",
            format_sample_list(&symlink_samples)
        ));
    }
    if oversized_count > 0 {
        warnings.push(format!(
            "检查点已跳过 {oversized_count} 个超过 {} MiB 的大文件{}",
            MAX_SNAPSHOT_FILE_BYTES / (1024 * 1024),
            format_sample_list(&oversized_samples)
        ));
    }
    if special_count > 0 {
        warnings.push(format!("检查点已跳过 {special_count} 个特殊文件"));
    }
    if partial {
        warnings.push(format!(
            "工作区体积或条目数超过单次快照预算（256 MiB / {} 条），已降级仅快照前 {} 个核心文件（恢复时不会删除未纳入文件）",
            MAX_FILES,
            files.len()
        ));
    }

    Ok(InventoryResult {
        files,
        directories,
        partial,
        skipped_paths,
        warnings,
    })
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn is_valid_hex_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("检查点文件超过大小限制".to_string());
    }
    Ok(bytes)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn load_manifest(root: &Path, base: &Path, id: &str) -> Result<(PathBuf, Manifest), String> {
    if !valid_id(id) {
        return Err("无效检查点编号".to_string());
    }
    let directory = storage_root(root, base, false)?.join(id);
    for path in [&directory, &directory.join("manifest.json")] {
        if is_link(&fs::symlink_metadata(path).map_err(|e| e.to_string())?) {
            return Err("检查点存储不得包含链接".to_string());
        }
    }
    let manifest_path = directory.join("manifest.json");
    if fs::metadata(&manifest_path)
        .map_err(|e| e.to_string())?
        .len()
        > 8 * 1024 * 1024
    {
        return Err("检查点清单过大".to_string());
    }
    let manifest: Manifest =
        serde_json::from_slice(&read_limited(&manifest_path, 8 * 1024 * 1024)?)
            .map_err(|e| format!("检查点清单无效: {e}"))?;
    if !matches!(manifest.version, 1 | 2)
        || manifest.workspace != root.to_string_lossy()
        || manifest.checkpoint.id != id
        || manifest.files.len() + manifest.directories.len() > MAX_FILES
        || manifest.checkpoint.turn == 0
        || manifest.checkpoint.run_id.trim().is_empty()
        || manifest.checkpoint.created_at > 8_640_000_000_000_000
    {
        return Err("检查点不属于当前工作区或格式不受支持".to_string());
    }
    let mut paths = HashSet::new();
    let mut total = 0_u64;
    for file in &manifest.files {
        snapshot_path(root, &file.path)?;
        if manifest.version == 2 && !is_valid_hex_digest(&file.digest) {
            return Err("检查点清单包含无效内容摘要".to_string());
        }
        if !paths.insert(path_key(&file.path)) {
            return Err("检查点清单包含重复路径".to_string());
        }
        total = total.checked_add(file.bytes).ok_or("检查点大小溢出")?;
    }
    for directory in &manifest.directories {
        snapshot_path(root, directory)?;
        if !paths.insert(path_key(directory)) {
            return Err("检查点清单包含冲突路径".to_string());
        }
    }
    for skipped in &manifest.skipped_paths {
        snapshot_path(root, skipped)?;
    }
    let directories: HashSet<_> = manifest
        .directories
        .iter()
        .map(|path| path_key(path))
        .collect();
    for path in manifest
        .files
        .iter()
        .map(|file| file.path.as_str())
        .chain(manifest.directories.iter().map(String::as_str))
    {
        if let Some((parent, _)) = path.rsplit_once('/') {
            if !directories.contains(&path_key(parent)) {
                return Err("检查点清单缺少父目录或存在文件目录冲突".to_string());
            }
        }
    }
    if total > MAX_BYTES {
        return Err("检查点大小超过限制".to_string());
    }
    Ok((directory, manifest))
}

fn read_snapshot_blob(
    storage: &Path,
    directory: &Path,
    version: u32,
    index: usize,
    file: &SnapshotFile,
) -> Result<Vec<u8>, String> {
    let backup = match version {
        1 => directory.join(index.to_string()),
        2 => {
            if !is_valid_hex_digest(&file.digest) {
                return Err("检查点对象摘要无效".to_string());
            }
            let blobs_dir = storage.join(BLOB_DIR);
            if is_link(&fs::symlink_metadata(&blobs_dir).map_err(|e| e.to_string())?) {
                return Err("检查点对象存储不得为链接".to_string());
            }
            blobs_dir.join(&file.digest)
        }
        _ => return Err("不支持的检查点格式版本".to_string()),
    };
    let metadata = fs::symlink_metadata(&backup).map_err(|e| e.to_string())?;
    if is_link(&metadata) || !metadata.is_file() || metadata.len() != file.bytes {
        return Err("检查点备份文件无效".to_string());
    }
    let bytes = read_limited(&backup, file.bytes)?;
    if bytes.len() as u64 != file.bytes || digest(&bytes) != file.digest {
        return Err("检查点备份校验失败".to_string());
    }
    Ok(bytes)
}

fn store_cas_blob(blobs_dir: &Path, hash: &str, bytes: &[u8]) -> Result<(), String> {
    let target = blobs_dir.join(hash);
    match fs::symlink_metadata(&target) {
        Ok(meta) => {
            if is_link(&meta) || !meta.is_file() {
                return Err("检查点对象存储路径无效".to_string());
            }
            if meta.len() == bytes.len() as u64 {
                return Ok(());
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.to_string()),
    }
    let temp = blobs_dir.join(format!(".tmp-{hash}-{:016x}", rand::random::<u64>()));
    fs::write(&temp, bytes).map_err(|e| e.to_string())?;
    fs::rename(&temp, &target).map_err(|e| {
        let _ = fs::remove_file(&temp);
        e.to_string()
    })
}

fn collect_dir_bytes(path: &Path) -> u64 {
    let mut total = 0_u64;
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if is_link(&meta) {
            continue;
        }
        if meta.is_file() {
            total = total.saturating_add(meta.len());
        } else if meta.is_dir() {
            total = total.saturating_add(collect_dir_bytes(&entry.path()));
        }
    }
    total
}

/// 按总容量与条数上限清理最旧检查点，并回收不再被任何检查点引用的 CAS 对象
fn prune_storage(
    root: &Path,
    storage_base: &Path,
    storage: &Path,
    max_storage_bytes: u64,
    max_checkpoints: usize,
    protected_id: Option<&str>,
) -> Result<(), String> {
    let blobs_dir = storage.join(BLOB_DIR);
    let now = std::time::SystemTime::now();
    let stale_cutoff = std::time::Duration::from_secs(3600);

    // 清理崩溃遗留的临时目录/对象文件
    if let Ok(entries) = fs::read_dir(storage) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("pending-") {
                if let Ok(meta) = fs::symlink_metadata(entry.path()) {
                    let is_stale = meta
                        .modified()
                        .ok()
                        .and_then(|m| now.duration_since(m).ok())
                        .is_some_and(|age| age > stale_cutoff);
                    if is_stale && !is_link(&meta) && meta.is_dir() {
                        let _ = fs::remove_dir_all(entry.path());
                    }
                }
            }
        }
    }
    if blobs_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&blobs_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with(".tmp-") {
                    if let Ok(meta) = fs::symlink_metadata(entry.path()) {
                        let is_stale = meta
                            .modified()
                            .ok()
                            .and_then(|m| now.duration_since(m).ok())
                            .is_some_and(|age| age > stale_cutoff);
                        if is_stale && !is_link(&meta) && meta.is_file() {
                            let _ = fs::remove_file(entry.path());
                        }
                    }
                }
            }
        }
    }

    struct StoredCheckpoint {
        id: String,
        created_at: u64,
        dir_bytes: u64,
        version: u32,
        digests: Vec<String>,
    }

    let mut stored = Vec::new();
    let Ok(entries) = fs::read_dir(storage) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let id = entry.file_name().to_string_lossy().to_string();
        if id.starts_with("pending-") || id == RUN_LEDGER_DIR || id == UI_BACKUP_DIR || id == BLOB_DIR {
            continue;
        }
        if let Ok((dir, manifest)) = load_manifest(root, storage_base, &id) {
            let digests = if manifest.version == 2 {
                manifest.files.iter().map(|f| f.digest.clone()).collect()
            } else {
                Vec::new()
            };
            stored.push(StoredCheckpoint {
                id,
                created_at: manifest.checkpoint.created_at,
                dir_bytes: collect_dir_bytes(&dir),
                version: manifest.version,
                digests,
            });
        }
    }

    // 最旧优先排序（LRU / FIFO 淘汰顺序）
    stored.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));

    let mut blob_sizes: HashMap<String, u64> = HashMap::new();
    if blobs_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&blobs_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !is_valid_hex_digest(&name) {
                    continue;
                }
                if let Ok(meta) = fs::symlink_metadata(entry.path()) {
                    if !is_link(&meta) && meta.is_file() {
                        blob_sizes.insert(name, meta.len());
                    }
                }
            }
        }
    }

    let compute_ref_counts = |items: &[StoredCheckpoint]| -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        for item in items {
            if item.version == 2 {
                for hash in &item.digests {
                    *counts.entry(hash.clone()).or_insert(0) += 1;
                }
            }
        }
        counts
    };

    let mut ref_counts = compute_ref_counts(&stored);
    let mut total_bytes: u64 = stored.iter().map(|s| s.dir_bytes).sum::<u64>()
        + blob_sizes.values().copied().sum::<u64>();

    // 先淘汰最旧的未受保护检查点，并同步扣减不再被引用的 CAS 对象体积
    let keep_min = if protected_id.is_some() || max_checkpoints > 0 { 1 } else { 0 };
    let mut evicted_any = false;
    let mut idx = 0;
    while (stored.len() > max_checkpoints.max(keep_min) || (total_bytes > max_storage_bytes && stored.len() > keep_min))
        && idx < stored.len()
    {
        if protected_id == Some(stored[idx].id.as_str()) {
            idx += 1;
            continue;
        }
        let victim = stored.remove(idx);
        let victim_dir = storage.join(&victim.id);
        if fs::symlink_metadata(&victim_dir)
            .map(|m| !is_link(&m) && m.is_dir())
            .unwrap_or(false)
        {
            if fs::remove_dir_all(&victim_dir).is_ok() {
                evicted_any = true;
                total_bytes = total_bytes.saturating_sub(victim.dir_bytes);
                if victim.version == 2 {
                    for hash in victim.digests {
                        if let Some(cnt) = ref_counts.get_mut(&hash) {
                            *cnt -= 1;
                            if *cnt == 0 {
                                ref_counts.remove(&hash);
                                if let Some(size) = blob_sizes.remove(&hash) {
                                    total_bytes = total_bytes.saturating_sub(size);
                                }
                                let _ = fs::remove_file(blobs_dir.join(&hash));
                            }
                        }
                    }
                }
            }
        }
    }

    // 兜底扫除未被任何留存检查点引用的孤立 CAS 对象
    if blobs_dir.is_dir() {
        let orphan_hashes: Vec<String> = blob_sizes
            .keys()
            .filter(|hash| !ref_counts.contains_key(*hash))
            .cloned()
            .collect();
        for hash in orphan_hashes {
            let _ = fs::remove_file(blobs_dir.join(&hash));
        }
    }
    let _ = evicted_any;
    Ok(())
}

impl CheckpointStore {
    pub fn new(workspace_root: &Path, run_id: &str) -> Self {
        Self::with_storage(workspace_root, run_id, &default_storage_base())
    }
    pub fn with_storage(workspace_root: &Path, run_id: &str, storage_base: &Path) -> Self {
        Self {
            workspace_root: workspace_root.to_path_buf(),
            storage_base: storage_base.to_path_buf(),
            run_id: run_id.to_string(),
            entries: Vec::new(),
            max_storage_bytes: DEFAULT_MAX_STORAGE_BYTES,
            max_checkpoints: DEFAULT_MAX_CHECKPOINTS,
            last_warnings: Vec::new(),
        }
    }
    pub fn with_limits(mut self, max_storage_bytes: u64, max_checkpoints: usize) -> Self {
        self.max_storage_bytes = max_storage_bytes;
        self.max_checkpoints = max_checkpoints;
        self
    }
    pub fn run_id(&self) -> &str {
        &self.run_id
    }
    pub fn entries(&self) -> &[Checkpoint] {
        &self.entries
    }
    pub fn last_warnings(&self) -> &[String] {
        &self.last_warnings
    }
    pub fn storage_directory(&self) -> Result<PathBuf, String> {
        storage_root(
            &canonical_workspace(&self.workspace_root)?,
            &self.storage_base,
            false,
        )
    }

    /// 先完成快照再允许副作用；失败的半成品不进入可恢复列表。
    pub fn capture_turn(&mut self, turn: u32) -> Result<Checkpoint, String> {
        if turn == 0 || self.run_id.trim().is_empty() {
            return Err("检查点轮次或运行编号无效".to_string());
        }
        let root = canonical_workspace(&self.workspace_root)?;
        let inv = inventory(&root)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_millis() as u64;
        let created_at = Self::list_with_storage(&root, &self.storage_base)?
            .first()
            .map(|checkpoint| now.max(checkpoint.created_at + 1))
            .unwrap_or(now);
        let checkpoint = Checkpoint {
            id: format!("{created_at}-{:016x}", rand::random::<u64>()),
            created_at,
            turn,
            run_id: self.run_id.clone(),
        };
        let storage = storage_root(&root, &self.storage_base, true)?;
        let blobs_dir = storage.join(BLOB_DIR);
        ensure_real_dir(&blobs_dir)?;

        let pending = storage.join(format!("pending-{}", checkpoint.id));
        fs::create_dir(&pending).map_err(|e| e.to_string())?;
        let mut warnings = inv.warnings;
        let result = (|| {
            let mut entries = Vec::new();
            let mut total = 0_u64;
            let mut partial = inv.partial;
            let mut skipped_paths = inv.skipped_paths;
            for source in &inv.files {
                let Ok(metadata) = fs::symlink_metadata(source) else {
                    continue;
                };
                if is_link(&metadata)
                    || !metadata.is_file()
                    || !source
                        .canonicalize()
                        .map_err(|e| e.to_string())?
                        .starts_with(&root)
                {
                    let rel = relative_string(source, &root).unwrap_or_else(|_| source.display().to_string());
                    warnings.push(format!("快照期间路径状态变化，已跳过: {rel}"));
                    continue;
                }
                let rel = relative_string(source, &root)?;
                if metadata.len() > MAX_SNAPSHOT_FILE_BYTES {
                    skipped_paths.push(rel.clone());
                    warnings.push(format!("快照期间文件膨胀超过单文件上限，已跳过: {rel}"));
                    continue;
                }
                let bytes = read_limited(source, MAX_SNAPSHOT_FILE_BYTES)?;
                if total.saturating_add(bytes.len() as u64) > MAX_BYTES {
                    partial = true;
                    skipped_paths.push(rel);
                    continue;
                }
                total += bytes.len() as u64;
                let file_digest = digest(&bytes);
                store_cas_blob(&blobs_dir, &file_digest, &bytes)?;
                entries.push(SnapshotFile {
                    path: rel,
                    bytes: bytes.len() as u64,
                    digest: file_digest,
                });
            }
            let manifest = Manifest {
                version: 2,
                workspace: root.to_string_lossy().to_string(),
                checkpoint: checkpoint.clone(),
                files: entries,
                directories: inv.directories,
                partial,
                skipped_paths,
                warnings: warnings.clone(),
            };
            fs::write(
                pending.join("manifest.json"),
                serde_json::to_vec(&manifest).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            fs::rename(&pending, storage.join(&checkpoint.id)).map_err(|e| e.to_string())
        })();
        if result.is_err()
            && pending.parent() == Some(storage.as_path())
            && !is_link(&fs::symlink_metadata(&pending).map_err(|e| e.to_string())?)
        {
            let _ = fs::remove_dir_all(&pending);
        }
        result?;
        if let Err(err) = prune_storage(
            &root,
            &self.storage_base,
            &storage,
            self.max_storage_bytes,
            self.max_checkpoints,
            Some(&checkpoint.id),
        ) {
            tracing::warn!("检查点 LRU 清理失败: {}", err);
        }
        for warning in &warnings {
            tracing::warn!(turn, run_id = %self.run_id, "{}", warning);
        }
        self.last_warnings = warnings;
        self.entries.push(checkpoint.clone());
        Ok(checkpoint)
    }

    /// 保留内部逐文件调用入口，其保护范围现在是整个工作区快照。
    pub fn backup_before_write(&mut self, path: &str) -> Result<bool, String> {
        resolve_tool_path(path, &self.workspace_root)?;
        self.capture_turn(self.entries.len() as u32 + 1)?;
        Ok(true)
    }

    pub fn rollback_all(&self) -> Result<usize, String> {
        if let Some(checkpoint) = self.entries.first() {
            Self::restore_with_storage(&self.workspace_root, &checkpoint.id, &self.storage_base)?;
        }
        Ok(self.entries.len())
    }

    /// 读取检查点中某个文件的原始字节（校验摘要）；该文件不在快照中时返回 None
    pub fn read_file(&self, checkpoint_id: &str, relative: &str) -> Result<Option<Vec<u8>>, String> {
        let root = canonical_workspace(&self.workspace_root)?;
        let storage = storage_root(&root, &self.storage_base, false)?;
        let (directory, manifest) = load_manifest(&root, &self.storage_base, checkpoint_id)?;
        let Some((index, file)) = manifest
            .files
            .iter()
            .enumerate()
            .find(|(_, file)| path_key(&file.path) == path_key(relative))
        else {
            return Ok(None);
        };
        read_snapshot_blob(&storage, &directory, manifest.version, index, file).map(Some)
    }

    pub fn storage_base(&self) -> &Path {
        &self.storage_base
    }

    pub fn list(workspace_root: &Path) -> Result<Vec<Checkpoint>, String> {
        Self::list_with_storage(workspace_root, &default_storage_base())
    }
    pub fn list_with_storage(
        workspace_root: &Path,
        storage_base: &Path,
    ) -> Result<Vec<Checkpoint>, String> {
        let root = canonical_workspace(workspace_root)?;
        let storage = storage_root(&root, storage_base, false)?;
        if !storage.exists() {
            return Ok(Vec::new());
        }
        let mut checkpoints = Vec::new();
        for entry in fs::read_dir(storage).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let id = entry.file_name().to_string_lossy().to_string();
            // 运行改动账本、CAS 对象池与界面备份共用存储目录，不属于可恢复的检查点
            if id.starts_with("pending-")
                || id == RUN_LEDGER_DIR
                || id == UI_BACKUP_DIR
                || id == BLOB_DIR
            {
                continue;
            }
            let (_, manifest) = load_manifest(&root, storage_base, &id)?;
            checkpoints.push(manifest.checkpoint);
        }
        checkpoints.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.id.cmp(&left.id))
        });
        Ok(checkpoints)
    }

    /// 恢复前先验证全部备份，任何清单或内容损坏都不会触发文件删除。
    pub fn restore(workspace_root: &Path, id: &str) -> Result<(), String> {
        Self::restore_with_storage(workspace_root, id, &default_storage_base())
    }
    pub fn restore_with_storage(
        workspace_root: &Path,
        id: &str,
        storage_base: &Path,
    ) -> Result<(), String> {
        let root = canonical_workspace(workspace_root)?;
        let storage = storage_root(&root, storage_base, false)?;
        let (directory, manifest) = load_manifest(&root, storage_base, id)?;
        let current_inv = inventory(&root)?;
        let mut contents = Vec::with_capacity(manifest.files.len());
        for (index, file) in manifest.files.iter().enumerate() {
            contents.push(read_snapshot_blob(
                &storage,
                &directory,
                manifest.version,
                index,
                file,
            )?);
        }
        let wanted_files: HashSet<_> = manifest
            .files
            .iter()
            .map(|file| path_key(&file.path))
            .collect();
        let skipped_files: HashSet<_> = manifest
            .skipped_paths
            .iter()
            .map(|path| path_key(path))
            .collect();
        let wanted_directories: HashSet<_> = manifest
            .directories
            .iter()
            .map(|path| path_key(path))
            .collect();

        // 仅在完整快照时清理快照后新增的文件和空目录；部分快照绝不误删未纳入的大文件/条目
        if !manifest.partial {
            for file in current_inv.files {
                let rel_key = path_key(&relative_string(&file, &root)?);
                if !wanted_files.contains(&rel_key) && !skipped_files.contains(&rel_key) {
                    fs::remove_file(&file).map_err(|e| format!("删除新建文件失败: {e}"))?;
                }
            }
            let mut current_directories = current_inv.directories;
            current_directories.sort_by_key(|path| std::cmp::Reverse(path.len()));
            for path in current_directories {
                if !wanted_directories.contains(&path_key(&path)) {
                    let target = snapshot_path(&root, &path)?;
                    match fs::remove_dir(&target) {
                        Ok(()) => {}
                        Err(_)
                            if fs::read_dir(&target)
                                .map(|mut entries| entries.next().is_some())
                                .unwrap_or(false) => {}
                        Err(error) => return Err(error.to_string()),
                    }
                }
            }
        }
        for path in &manifest.directories {
            fs::create_dir_all(snapshot_path(&root, path)?).map_err(|e| e.to_string())?;
        }
        for (file, bytes) in manifest.files.iter().zip(contents) {
            let target = snapshot_path(&root, &file.path)?;
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            // 替换目录项，避免覆盖硬链接时同时改写工作区外的同一 inode。
            let temporary =
                target.with_file_name(format!(".yachiyo-restore-{:016x}", rand::random::<u64>()));
            use std::io::Write;
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .map_err(|e| e.to_string())?;
            let result = output.write_all(&bytes).map_err(|e| e.to_string());
            drop(output);
            if let Err(error) =
                result.and_then(|_| fs::rename(&temporary, &target).map_err(|e| e.to_string()))
            {
                let _ = fs::remove_file(&temporary);
                return Err(error);
            }
        }
        Ok(())
    }
}

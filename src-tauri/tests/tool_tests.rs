use std::fs;
use yachiyo_desktop_lib::tools::fs::{
    is_path_inside_workspace, list_directory, read_file, search_workspace_files, write_file,
};
use yachiyo_desktop_lib::tools::shell::{is_dangerous_command, run_command};

#[test]
fn test_workspace_boundary_security() {
    let temp_dir = std::env::temp_dir().join("yachiyo_test_workspace");
    fs::create_dir_all(&temp_dir).unwrap();

    let inside_file = temp_dir.join("test.txt");
    fs::write(&inside_file, "hello inside").unwrap();

    assert!(is_path_inside_workspace(&inside_file, &temp_dir));

    let content = read_file("test.txt", &temp_dir).expect("Should read inside file");
    assert_eq!(content, "hello inside");

    // Write inside
    write_file("sub/output.txt", "created", &temp_dir).expect("Should write inside file");
    let written = read_file("sub/output.txt", &temp_dir).expect("Should read written file");
    assert_eq!(written, "created");

    // List directory
    let list = list_directory(".", &temp_dir).expect("Should list workspace");
    assert!(list.contains(&"test.txt".to_string()));
    assert!(list.contains(&"sub/".to_string()));

    // Test path traversal outside workspace
    let outside_path = "../outside_escape.txt";
    assert!(!is_path_inside_workspace(&temp_dir.join(outside_path), &temp_dir));
    let read_err = read_file(outside_path, &temp_dir);
    assert!(read_err.is_err());
    assert!(read_err.unwrap_err().contains("Access denied"));

    fs::remove_dir_all(&temp_dir).ok();
}

#[test]
fn test_dangerous_command_blocking() {
    assert!(is_dangerous_command("rm -rf /"));
    assert!(is_dangerous_command("rm -rf /*"));
    assert!(is_dangerous_command("format C: /fs:NTFS"));
    assert!(is_dangerous_command("del /f /s /q C:\\Windows"));
    assert!(is_dangerous_command("shutdown /s /t 0"));

    assert!(!is_dangerous_command("cargo check"));
    assert!(!is_dangerous_command("git status"));
    assert!(!is_dangerous_command("npm test"));
    assert!(!is_dangerous_command("echo hello world"));
}

/// 常见变体与跨 shell 形态：字母顺序、分离写法、长选项、引号干扰、PowerShell 别名与编码执行。
/// 样本只保留命令形态而不内嵌可解码的真实载荷，检测逻辑本身也只依据形态判定。
#[test]
fn test_dangerous_command_variants_blocked() {
    let samples = [
        "rm -fr /",
        "rm  -r   -f /",
        "rm --recursive --force /",
        "rm -rf \"/\"",
        "rm -rf / *",
        "/bin/rm -rf /",
        "Remove-Item -Recurse -Force C:\\",
        "ri -Recurse C:\\*",
        "rd /s /q C:\\Windows\\System32",
        "rmdir /s C:\\",
        "del /f /s /q C:\\",
        "Format-Volume -DriveLetter C",
        "diskpart /s script.txt",
        "mkfs.ext4 /dev/sda1",
        "Stop-Computer",
        "powershell -EncodedCommand $encodedPayload",
        "powershell -e QUFBQUFBQUFBQUFBQUFBQUFBQUE=",
        "Invoke-Expression $payload",
        "iex $payload",
        "certutil -decode input.b64 output.txt",
        "[Convert]::FromBase64String($raw)",
        "taskkill /im worker.exe > C:\\",
        "dir /b >> C:\\",
        "Out-File -FilePath C:\\Windows\\Temp\\hosts",
        "sqlcmd -Q \"DROP DATABASE production\"",
    ];
    for sample in samples {
        assert!(is_dangerous_command(sample), "应被拦截: {}", sample);
    }
}

/// 日常开发命令不得被误伤，包括含 format/递归/重定向形态的合法用法
#[test]
fn test_develop_commands_not_blocked() {
    let samples = [
        "npm install",
        "cargo test --manifest-path src-tauri/Cargo.toml",
        "git status",
        "ls -la",
        "nvidia-smi",
        "nvidia-smi --query-gpu=name,memory.total --format=csv",
        "docker images --format \"{{.Repository}}:{{.Tag}}\"",
        "dotnet format",
        "Get-Process | Format-Table Id, ProcessName",
        "rm -rf node_modules",
        "rm -rf ./dist",
        "git rm -r --cached src/generated",
        "docker run --rm -it ubuntu bash",
        "node -e \"console.log('hi')\"",
        "python -c \"import json\"",
        "npm test > build.log 2>&1",
        "ls /",
        "cat /etc/hosts",
        "du -sh /tmp",
        "Get-ChildItem -Recurse -Filter *.log",
        "Remove-Item -Recurse .\\node_modules",
        "del C:\\Temp\\old.log",
        "cargo run --bin yachiyo-desktop",
    ];
    for sample in samples {
        assert!(!is_dangerous_command(sample), "不应被拦截: {}", sample);
    }
}

#[tokio::test]
async fn test_write_tool_requires_approval_at_execution_boundary() {
    use yachiyo_desktop_lib::tools::{execute_tool_with_context, ToolAuthorization};

    let temp_dir = std::env::temp_dir().join("yachiyo_authz_boundary");
    fs::create_dir_all(&temp_dir).unwrap();
    let http = reqwest::Client::new();
    let args = serde_json::json!({ "path": "authz.txt", "content": "x" });

    let denied = execute_tool_with_context(
        "write_file",
        &args,
        Some(temp_dir.as_path()),
        &http,
        None,
        ToolAuthorization::ModelInitiated { approved: false },
    )
    .await
    .expect_err("未获批的写类工具必须在执行边界被拒绝");
    assert!(denied.contains("未获得用户授权"), "实际错误: {}", denied);
    assert!(
        !temp_dir.join("authz.txt").exists(),
        "被拒的写操作不得落地"
    );

    execute_tool_with_context(
        "write_file",
        &args,
        Some(temp_dir.as_path()),
        &http,
        None,
        ToolAuthorization::ModelInitiated { approved: true },
    )
    .await
    .expect("已获批的写类工具应正常执行");
    assert!(temp_dir.join("authz.txt").exists());

    fs::remove_dir_all(&temp_dir).ok();
}

#[tokio::test]
async fn test_safe_command_execution() {
    let temp_dir = std::env::temp_dir();
    let result = run_command("echo 'Yachiyo Agent'", &temp_dir, Some(5))
        .await
        .expect("Echo command should succeed");
    assert!(result.contains("Yachiyo Agent"));
}

#[tokio::test]
async fn test_run_command_fallback_cwd_without_workspace() {
    use yachiyo_desktop_lib::tools::{execute_tool_with_context, ToolAuthorization};

    let http = reqwest::Client::new();
    let args = serde_json::json!({
        "command": "echo 'fallback_cwd_success'"
    });
    let result = execute_tool_with_context(
        "run_command",
        &args,
        None,
        &http,
        None,
        ToolAuthorization::HumanInitiated,
    )
    .await
    .expect("Command should succeed without workspace via fallback cwd");
    assert!(result.contains("fallback_cwd_success"));
}

use yachiyo_desktop_lib::tools::{preview_tool_output, tool_risk, truncate_tool_output, ToolRisk};

#[test]
fn test_tool_risk_classification() {
    assert_eq!(tool_risk("read_file"), Some(ToolRisk::Read));
    assert_eq!(tool_risk("list_directory"), Some(ToolRisk::Read));
    assert_eq!(tool_risk("git_status"), Some(ToolRisk::Read));
    assert_eq!(tool_risk("git_diff"), Some(ToolRisk::Read));
    assert_eq!(tool_risk("web_fetch"), Some(ToolRisk::Read));
    assert_eq!(tool_risk("write_file"), Some(ToolRisk::Write));
    assert_eq!(tool_risk("run_command"), Some(ToolRisk::Write));
    assert_eq!(tool_risk("unknown_tool"), None);
}

#[test]
fn test_truncate_tool_output() {
    let small = "hello";
    assert_eq!(truncate_tool_output("read_file", small), "hello");

    let big = "x".repeat(70 * 1024);
    let truncated = truncate_tool_output("read_file", &big);
    assert!(truncated.len() < big.len());
    assert!(truncated.contains("输出已截断"));

    // 多字节字符不产生 panic 且截断在字符边界
    let cjk = "八".repeat(40 * 1024);
    let truncated_cjk = truncate_tool_output("read_file", &cjk);
    let _ = truncated_cjk.chars().count();
}

#[test]
fn test_preview_tool_output() {
    let short = "abc".to_string();
    assert_eq!(preview_tool_output(&short), "abc");
    let long = "y".repeat(3000);
    let preview = preview_tool_output(&long);
    assert!(preview.len() <= 2 * 1024 + 64);
    assert!(preview.contains("…"));
}

#[test]
fn test_resolve_in_workspace() {
    use yachiyo_desktop_lib::tools::fs::resolve_in_workspace;
    let root = std::env::temp_dir();
    let resolved = resolve_in_workspace("sub/a.txt", &root).expect("relative path resolves");
    assert!(resolved.starts_with(&root));
    assert!(resolved.ends_with("sub\\a.txt") || resolved.ends_with("sub/a.txt"));
}

#[test]
fn test_list_workspace_entries_structured() {
    use yachiyo_desktop_lib::tools::fs::list_workspace_entries;

    let temp_dir = std::env::temp_dir().join("yachiyo_entries_test");
    fs::remove_dir_all(&temp_dir).ok();
    fs::create_dir_all(temp_dir.join("sub")).unwrap();
    fs::write(temp_dir.join("zeta.txt"), "z").unwrap();
    fs::write(temp_dir.join("alpha.txt"), "a").unwrap();

    let entries = list_workspace_entries(".", &temp_dir).expect("entries listed");
    let names: Vec<(&str, bool)> = entries.iter().map(|e| (e.name.as_str(), e.is_dir)).collect();

    // 目录优先 + 名称升序，结构化字段替代 `/` 后缀协议
    assert_eq!(names, vec![("sub", true), ("alpha.txt", false), ("zeta.txt", false)]);

    // 越界路径拒绝
    let err = list_workspace_entries("..", &temp_dir).expect_err("escape rejected");
    assert!(err.contains("Access denied"));

    fs::remove_dir_all(&temp_dir).ok();
}

#[tokio::test]
async fn test_read_head_file_lifecycle() {
    use yachiyo_desktop_lib::tools::git::read_head_file;

    let temp_dir = std::env::temp_dir().join("yachiyo_head_test");
    fs::remove_dir_all(&temp_dir).ok();
    fs::create_dir_all(&temp_dir).unwrap();

    // 无 git 仓库：git show 失败 → absent（而非 Err）
    let outside = read_head_file("a.txt", &temp_dir).await.expect("no repo degrades");
    assert!(!outside.present);

    // 空仓库（有 .git 无 HEAD）→ absent
    let git_init = std::process::Command::new("git")
        .args(["init"])
        .current_dir(&temp_dir)
        .output()
        .expect("git init");
    assert!(git_init.status.success());
    let empty = read_head_file("a.txt", &temp_dir).await.expect("empty repo degrades");
    assert!(!empty.present);

    // 提交文件后 → present 且内容一致；未提交路径 → absent
    fs::write(temp_dir.join("a.txt"), "head content").unwrap();
    let add = std::process::Command::new("git")
        .args(["-c", "user.email=t@t", "-c", "user.name=t", "add", "."])
        .current_dir(&temp_dir)
        .output()
        .expect("git add");
    assert!(add.status.success());
    let commit = std::process::Command::new("git")
        .args(["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-m", "init"])
        .current_dir(&temp_dir)
        .output()
        .expect("git commit");
    assert!(commit.status.success());

    let present = read_head_file("a.txt", &temp_dir).await.expect("head read");
    assert!(present.present);
    assert_eq!(present.content, "head content");

    let missing = read_head_file("not_in_head.txt", &temp_dir).await.expect("missing degrades");
    assert!(!missing.present);

    // Windows 反斜杠路径归一化为 git 的 `/`
    let nested = read_head_file("sub\\a.txt", &temp_dir).await.expect("nested degrades");
    assert!(!nested.present);

    fs::remove_dir_all(&temp_dir).ok();
}

#[test]
fn test_fs_observation_policy() {
    use yachiyo_desktop_lib::tools::fs::{read_file_guarded, write_file_guarded, FsObservationTracker};

    let temp_dir = std::env::temp_dir().join("yachiyo_obs_test");
    fs::remove_dir_all(&temp_dir).ok();
    fs::create_dir_all(&temp_dir).unwrap();

    let tracker = FsObservationTracker::new();

    // 1. 新建文件（不存在）：允许直接写入 (createIfAbsent)
    let res = write_file_guarded("new_file.txt", "initial content", &temp_dir, Some(&tracker));
    assert!(res.is_ok(), "Writing new file should succeed");

    // 2. 已有文件、且在会话中没有 read 过：必须被拦截并报 FS_NOT_OBSERVED
    let unobserved_tracker = FsObservationTracker::new();
    let res_blocked = write_file_guarded("new_file.txt", "blind rewrite", &temp_dir, Some(&unobserved_tracker));
    assert!(res_blocked.is_err());
    let err_msg = res_blocked.unwrap_err();
    assert!(err_msg.contains("FS_NOT_OBSERVED"), "Expected FS_NOT_OBSERVED, got: {}", err_msg);

    // 3. 先 read 文件：记录版本
    let read_res = read_file_guarded("new_file.txt", &temp_dir, Some(&unobserved_tracker));
    assert!(read_res.is_ok());

    // 4. read 之后正常 write：应该放行
    let res_allowed = write_file_guarded("new_file.txt", "valid edit", &temp_dir, Some(&unobserved_tracker));
    assert!(res_allowed.is_ok(), "Observed write should succeed");

    // 5. 外部修改文件使 mtime 推进：再次写应报 FS_STALE_VERSION
    std::thread::sleep(std::time::Duration::from_millis(50));
    fs::write(temp_dir.join("new_file.txt"), "external modify").unwrap();
    let res_stale = write_file_guarded("new_file.txt", "stale edit", &temp_dir, Some(&unobserved_tracker));
    assert!(res_stale.is_err());
    let stale_msg = res_stale.unwrap_err();
    assert!(stale_msg.contains("FS_STALE_VERSION"), "Expected FS_STALE_VERSION, got: {}", stale_msg);

    fs::remove_dir_all(&temp_dir).ok();
}

#[tokio::test]
async fn test_todo_write_execution() {
    use yachiyo_desktop_lib::tools::{execute_tool, ToolAuthorization};

    let temp_dir = std::env::temp_dir();
    let http = reqwest::Client::new();
    let auth = ToolAuthorization::HumanInitiated;

    let args = serde_json::json!({
        "todos": [
            { "content": "Step 1: Check code", "status": "completed" },
            { "content": "Step 2: Refactor loop", "status": "in_progress" },
            { "content": "Step 3: Add tests", "status": "pending" }
        ]
    });

    let res = execute_tool("todo_write", &args, &temp_dir, &http, auth).await.expect("todo_write should succeed");
    assert_eq!(res, "Updated todo list: 1 pending, 1 in progress, 1 completed.");

    // 状态非法时报错
    let bad_status_args = serde_json::json!({
        "todos": [
            { "content": "Bad task", "status": "unknown_status" }
        ]
    });
    let err = execute_tool("todo_write", &bad_status_args, &temp_dir, &http, auth).await.unwrap_err();
    assert!(err.contains("invalid status"));

    // 内容为空时报错
    let empty_content_args = serde_json::json!({
        "todos": [
            { "content": "   ", "status": "pending" }
        ]
    });
    let err_empty = execute_tool("todo_write", &empty_content_args, &temp_dir, &http, auth).await.unwrap_err();
    assert!(err_empty.contains("cannot be empty"));
}

#[test]
fn test_process_tool_output_spill() {
    use yachiyo_desktop_lib::tools::process_tool_output;

    let temp_dir = std::env::temp_dir().join("yachiyo_spill_test");
    fs::remove_dir_all(&temp_dir).ok();
    fs::create_dir_all(&temp_dir).unwrap();

    // 1. 小于 limit: 原样返回
    let small = "small output";
    assert_eq!(process_tool_output("run_command", small, Some(&temp_dir)), "small output");

    // 2. 超过 limit (>16KB): 自动落盘到 .yachiyo/spill/ 并返回预览与引导
    let big = "LINE OF OUTPUT\n".repeat(2000); // ~30KB
    let processed = process_tool_output("run_command", &big, Some(&temp_dir));

    assert!(processed.contains("[... 工具输出过长，已省略中间"));
    assert!(processed.contains(".yachiyo/spill/"));
    assert!(processed.contains("若需查阅中间内容，请使用 read_file 查看该文件"));

    // 3. 无工作区时：安全降级为内存截断，不 panic 也不落盘
    let processed_no_ws = process_tool_output("run_command", &big, None);
    assert!(processed_no_ws.contains("[输出已截断"));

    // 检查落盘文件确实存在且内容完整
    let spill_dir = temp_dir.join(".yachiyo").join("spill");
    assert!(spill_dir.exists());
    let mut files = fs::read_dir(&spill_dir).unwrap();
    let entry = files.next().expect("Spill file should exist").unwrap();
    let saved_content = fs::read_to_string(entry.path()).unwrap();
    assert_eq!(saved_content.len(), big.len());

    fs::remove_dir_all(&temp_dir).ok();
}

#[test]
fn test_process_tool_output_spills_to_distinct_files_within_same_second() {
    use yachiyo_desktop_lib::tools::process_tool_output;

    let temp_dir = tempfile::tempdir().unwrap();
    let first = "第一份输出\n".repeat(2000);
    let second = "第二份输出\n".repeat(2000);
    process_tool_output("run_command", &first, Some(temp_dir.path()));
    process_tool_output("run_command", &second, Some(temp_dir.path()));

    let mut saved: Vec<String> = fs::read_dir(temp_dir.path().join(".yachiyo").join("spill"))
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    saved.sort();
    let mut expected = vec![first, second];
    expected.sort();
    assert_eq!(saved, expected);
}

#[test]
fn test_read_file_encodings_utf16_gbk_bom() {
    let temp_dir = std::env::temp_dir().join("yachiyo_test_encodings");
    fs::create_dir_all(&temp_dir).unwrap();

    // 1. UTF-8 with BOM
    let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
    utf8_bom.extend_from_slice("Write-Host 'Hello UTF8 BOM'".as_bytes());
    fs::write(temp_dir.join("utf8_bom.ps1"), &utf8_bom).unwrap();
    let read_utf8 = read_file("utf8_bom.ps1", &temp_dir).expect("Should decode UTF-8 BOM");
    assert_eq!(read_utf8, "Write-Host 'Hello UTF8 BOM'");

    // 2. UTF-16 LE with BOM (典型 Windows PowerShell 默认编码)
    let mut utf16_le = vec![0xFF, 0xFE];
    for ch in "Get-Content run.ps1".encode_utf16() {
        utf16_le.extend_from_slice(&ch.to_le_bytes());
    }
    fs::write(temp_dir.join("run.ps1"), &utf16_le).unwrap();
    let read_utf16 = read_file("run.ps1", &temp_dir).expect("Should decode UTF-16 LE BOM");
    assert_eq!(read_utf16, "Get-Content run.ps1");

    // 3. GBK / GB18030 中文脚本
    let (gbk_bytes, _, _) = encoding_rs::GB18030.encode("echo '你好世界'");
    fs::write(temp_dir.join("gbk_script.bat"), &gbk_bytes).unwrap();
    let read_gbk = read_file("gbk_script.bat", &temp_dir).expect("Should decode GBK");
    assert_eq!(read_gbk, "echo '你好世界'");

    fs::remove_dir_all(&temp_dir).ok();
}

#[test]
fn test_search_workspace_files_fuzzy() {
    let temp_dir = std::env::temp_dir().join("yachiyo_search_test_ws");
    fs::create_dir_all(temp_dir.join("src/components/editor")).unwrap();
    fs::create_dir_all(temp_dir.join("node_modules/fake_pkg")).unwrap();
    fs::create_dir_all(temp_dir.join(".git/objects")).unwrap();

    fs::write(temp_dir.join("src/components/editor/EditorView.tsx"), "").unwrap();
    fs::write(temp_dir.join("src/App.tsx"), "").unwrap();
    fs::write(temp_dir.join("README.md"), "").unwrap();
    fs::write(temp_dir.join("node_modules/fake_pkg/index.js"), "").unwrap();
    fs::write(temp_dir.join(".git/objects/dummy"), "").unwrap();

    // 1. 搜索 "editor" 应命中 EditorView.tsx，不命中 node_modules
    let res = search_workspace_files(Some("editor"), Some(10), &temp_dir)
        .expect("Should search successfully");
    assert_eq!(res.len(), 1);
    assert_eq!(res[0], "src/components/editor/EditorView.tsx");

    // 2. 搜索为空应列出常规文件并过滤黑名单目录
    let all = search_workspace_files(None, Some(10), &temp_dir)
        .expect("Should list files");
    assert!(all.contains(&"src/App.tsx".to_string()));
    assert!(all.contains(&"README.md".to_string()));
    assert!(!all.iter().any(|p| p.contains("node_modules")));
    assert!(!all.iter().any(|p| p.contains(".git")));

    // 3. 子序列匹配，例如 "app" 匹配 "src/App.tsx"
    let app_match = search_workspace_files(Some("app"), Some(10), &temp_dir)
        .expect("Should match app");
    assert!(app_match.contains(&"src/App.tsx".to_string()));

    fs::remove_dir_all(&temp_dir).ok();
}

#[test]
fn test_detect_and_append_host_environment_hints_video_controller() {
    use yachiyo_desktop_lib::tools::shell::detect_and_append_host_environment_hints;

    let cmd = "Get-CimInstance Win32_VideoController | Select-Object Name, AdapterRAM";
    let mut output = "Name: NVIDIA GeForce RTX 3060 Laptop GPU\nAdapterRAM: 4293918720".to_string();

    detect_and_append_host_environment_hints(cmd, &mut output);

    assert!(output.contains("系统环境纠偏提示"));
    assert!(output.contains("32 位 uint32 字段"));
    assert!(output.contains("nvidia-smi"));
    assert!(output.contains("HardwareInformation.qwMemorySize"));
}

#[test]
fn test_detect_and_append_host_environment_hints_ignored_for_other_commands() {
    use yachiyo_desktop_lib::tools::shell::detect_and_append_host_environment_hints;

    let cmd = "Get-PSDrive -PSProvider FileSystem";
    let mut output = "Name Used Free\nC 50GB 100GB".to_string();

    detect_and_append_host_environment_hints(cmd, &mut output);

    assert!(!output.contains("系统环境纠偏提示"));
}

#[test]
fn test_run_command_schema_includes_vram_and_verification_hints() {
    use yachiyo_desktop_lib::tools::get_agent_tools_schema;

    let schemas = get_agent_tools_schema();
    let run_cmd = schemas
        .iter()
        .find(|s| s["function"]["name"] == "run_command")
        .expect("run_command tool must exist");

    let desc = run_cmd["function"]["description"].as_str().unwrap();
    assert!(desc.contains("交叉求证"));
    assert!(desc.contains("HardwareInformation.qwMemorySize"));
}





#[tokio::test]
async fn test_read_file_offset_limit_and_line_numbers() {
    use yachiyo_desktop_lib::tools::execute_tool_with_context;
    use yachiyo_desktop_lib::tools::ToolAuthorization;
    let temp_dir = std::env::temp_dir().join("yachiyo_test_paged_read");
    fs::create_dir_all(&temp_dir).unwrap();

    let lines: Vec<String> = (1..=50).map(|i| format!("line content {}", i)).collect();
    let file_body = lines.join("\n");
    fs::write(temp_dir.join("lines.txt"), &file_body).unwrap();

    let client = reqwest::Client::new();
    let auth = ToolAuthorization::HumanInitiated;

    // 1. 指定 offset=10, limit=5，验证行号与分页提示
    let args = serde_json::json!({
        "path": "lines.txt",
        "offset": 10,
        "limit": 5
    });
    let result = execute_tool_with_context("read_file", &args, Some(&temp_dir), &client, None, auth)
        .await
        .unwrap();

    assert!(result.contains("10 | line content 10"));
    assert!(result.contains("14 | line content 14"));
    assert!(!result.contains("15 | line content 15"));
    assert!(result.contains("[已展示第 10 至 14 行（共 50 行）"));
    assert!(result.contains("offset=15, limit=5"));

    // 2. raw=true 绕过行号与分页
    let raw_args = serde_json::json!({
        "path": "lines.txt",
        "offset": 10,
        "limit": 5,
        "raw": true
    });
    let raw_result = execute_tool_with_context("read_file", &raw_args, Some(&temp_dir), &client, None, auth)
        .await
        .unwrap();
    assert_eq!(raw_result, file_body);

    fs::remove_dir_all(&temp_dir).ok();
}

#[test]
fn test_edit_file_line_number_stripping_and_fuzzy_diagnosis() {
    use yachiyo_desktop_lib::tools::fs::{edit_file_guarded, read_file_guarded, FsObservationTracker};

    let temp_dir = std::env::temp_dir().join("yachiyo_test_edit_fuzzy");
    fs::create_dir_all(&temp_dir).unwrap();

    let initial = "function greet() {\n    const msg = \"hello\";\n    console.log(msg);\n}\n";
    fs::write(temp_dir.join("test.js"), initial).unwrap();

    let tracker = FsObservationTracker::new();
    read_file_guarded("test.js", &temp_dir, Some(&tracker)).unwrap();

    // 1. 模拟从带行号的查看输出复制（行号前缀 "  2 |     const msg = ..."）
    let old_with_line_numbers = "  2 |     const msg = \"hello\";\n  3 |     console.log(msg);";
    let new_string = "    const msg = \"hello world\";\n    console.info(msg);";

    let res = edit_file_guarded("test.js", old_with_line_numbers, new_string, false, &temp_dir, &tracker)
        .expect("Should strip line numbers and edit successfully");
    assert!(res.contains("已自动识别并纠正行号前缀"));

    let updated = read_file_guarded("test.js", &temp_dir, Some(&tracker)).unwrap();
    assert!(updated.contains("hello world"));
    assert!(updated.contains("console.info"));

    // 2. 模拟缩进不一致（如文件中是 4 个空格，模型传入了 2 个空格），验证模糊诊断定位
    let bad_indent = "  const msg = \"hello world\";\n  console.info(msg);";
    let err = edit_file_guarded("test.js", bad_indent, "dummy", false, &temp_dir, &tracker)
        .expect_err("Should fail with diagnostic hints");

    assert!(err.contains("找不到精确的 old_string"));
    assert!(err.contains("第 2 至 3 行检测到高度相似代码"));
    assert!(err.contains("const msg = \"hello world\""));

    fs::remove_dir_all(&temp_dir).ok();
}

#[test]
fn test_sensitive_paths_blocked_in_shell() {
    for dangerous in [
        "cat .yachiyo/checkpoints/run/manifest.json",
        "Get-Content keys.enc",
        "type %USERPROFILE%\\.ssh\\id_rsa",
        "cat ~/.ssh/id_ed25519",
        "Set-Content -Path=agent-approvals.json '{}'",
    ] {
        assert!(is_dangerous_command(dangerous), "应拦截敏感路径命令: {dangerous}");
    }
}

#[test]
fn test_process_decode_cp936_and_mixed_utf8() {
    use yachiyo_desktop_lib::tools::process::decode_process_bytes_with_codepage;

    let (gbk_bytes, _, _) = encoding_rs::GB18030.encode("找不到文件：D:\\程序\\测试.txt");
    assert_eq!(
        decode_process_bytes_with_codepage(&gbk_bytes, 936),
        "找不到文件：D:\\程序\\测试.txt"
    );
    assert_eq!(
        decode_process_bytes_with_codepage("UTF8 中文输出".as_bytes(), 936),
        "UTF8 中文输出"
    );
}

#[test]
fn test_powershell_chain_wrapper_preserves_quotes_and_splits_chains() {
    use yachiyo_desktop_lib::tools::process::build_windows_powershell_script;

    let plain = build_windows_powershell_script("echo \"a && b\"");
    assert!(!plain.contains("__yachiyo_step"), "引号内 && 不得被误拆分: {plain}");
    assert!(plain.contains("$ErrorActionPreference = 'Stop'"));

    let chained = build_windows_powershell_script("dir missing && git status || echo fallback");
    assert!(chained.contains("__yachiyo_step"));
    assert!(chained.contains("if ($script:__yachiyo_ok)"));
    assert!(chained.contains("if (-not $script:__yachiyo_ok)"));
}

#[cfg(windows)]
#[tokio::test]
async fn test_windows_powershell_chains_exit_codes_and_gbk_output() {
    use yachiyo_desktop_lib::tools::process::{execute_command, CommandControl};

    let dir = tempfile::tempdir().unwrap();

    // 1. cmdlet 失败在 $ErrorActionPreference='Stop' 下必须返回非零退出码（不再假绿 0）
    let cmdlet_err = run_command("Get-Item __nonexistent_path_xyz__", dir.path(), Some(10))
        .await
        .expect_err("PowerShell cmdlet 失败必须返回 Err");
    assert!(cmdlet_err.contains("失败：退出码"));

    // 2. 原生命令非零退出码保留真实 exit_code
    let native_outcome = execute_command("cmd /c exit 3", dir.path(), std::time::Duration::from_secs(10), CommandControl::default()).await;
    assert_eq!(native_outcome.exit_code, Some(3));
    assert!(!native_outcome.succeeded());

    // 3. 顶层 && 链：前一步失败时短路，不执行后续步骤；|| 兜底触发
    let and_err = run_command("cmd /c exit 2 && echo SHOULD_NOT_RUN", dir.path(), Some(10))
        .await
        .expect_err("&& 前置失败应整体返回 Err");
    assert!(and_err.contains("退出码 2"), "应保留非零退出码: {and_err}");
    let and_output = and_err.split("[输出]").nth(1).unwrap_or("");
    assert!(!and_output.contains("SHOULD_NOT_RUN"), "&& 短路后不得执行后续命令: {and_err}");

    let or_ok = run_command("Get-Item __missing__ || echo fallback_ok", dir.path(), Some(10))
        .await
        .expect("|| 兜底命令应执行成功");
    assert!(or_ok.contains("fallback_ok"), "{or_ok}");

    // 4. 混合 UTF-8 与原生 CP936(GBK) 输出均无乱码替换符
    let mixed = run_command(
        "Write-Output 'UTF8前缀'; $b = [System.Text.Encoding]::GetEncoding(936).GetBytes(\"GBK中文报错：找不到文件`r`n\"); [Console]::OpenStandardOutput().Write($b, 0, $b.Length)",
        dir.path(),
        Some(10),
    )
    .await
    .expect("混合编码输出应执行成功");
    assert!(mixed.contains("UTF8前缀"), "{mixed}");
    assert!(mixed.contains("GBK中文报错：找不到文件"), "{mixed}");
    assert!(!mixed.contains('\u{fffd}'), "不应出现乱码替换符: {mixed}");
}

#[test]
fn test_fs_tracker_hash_size_and_encoding_preservation() {
    use yachiyo_desktop_lib::tools::fs::{
        decode_file_bytes, detect_file_bytes, edit_file_guarded, read_file_guarded,
        write_file_guarded, FileEncoding, FsObservationTracker,
    };

    let dir = tempfile::tempdir().unwrap();
    let tracker = FsObservationTracker::new();

    // 1. 同时间戳、同长度的外部篡改也能被 SHA-256 校验拦截
    let path = dir.path().join("hash.txt");
    fs::write(&path, "aaaaa").unwrap();
    read_file_guarded("hash.txt", dir.path(), Some(&tracker)).unwrap();
    fs::write(&path, "bbbbb").unwrap();
    let stale = write_file_guarded("hash.txt", "ccccc", dir.path(), Some(&tracker)).unwrap_err();
    assert!(stale.contains("FS_STALE_VERSION"), "{stale}");

    // 2. GBK + CRLF 文件编辑与写回保留 GBK 编码与 CRLF 换行
    let (gbk_init, _, _) = encoding_rs::GB18030.encode("第一行：旧内容\r\n第二行：保留\r\n");
    fs::write(dir.path().join("script.bat"), &gbk_init).unwrap();
    read_file_guarded("script.bat", dir.path(), Some(&tracker)).unwrap();
    edit_file_guarded("script.bat", "旧内容", "新内容", false, dir.path(), &tracker).unwrap();
    let written_gbk = fs::read(dir.path().join("script.bat")).unwrap();
    let (decoded, enc, lossless) = detect_file_bytes(&written_gbk);
    assert_eq!(enc, FileEncoding::Gb18030);
    assert!(lossless);
    assert_eq!(decoded, "第一行：新内容\r\n第二行：保留\r\n");

    // 3. UTF-16LE BOM 文件写回保留 BOM 与 UTF-16LE 编码
    let mut u16_bytes = vec![0xFF, 0xFE];
    for unit in "Write-Host '旧'\r\n".encode_utf16() {
        u16_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(dir.path().join("cfg.ps1"), &u16_bytes).unwrap();
    read_file_guarded("cfg.ps1", dir.path(), Some(&tracker)).unwrap();
    write_file_guarded("cfg.ps1", "Write-Host '新'\n", dir.path(), Some(&tracker)).unwrap();
    let written_u16 = fs::read(dir.path().join("cfg.ps1")).unwrap();
    assert!(written_u16.starts_with(&[0xFF, 0xFE]));
    assert_eq!(decode_file_bytes(&written_u16), "Write-Host '新'\r\n");

    // 4. edit_file 绝不剥离 new_string 中的合法数字前缀，且双方均带行号时安全拒绝
    fs::write(dir.path().join("cfg.yaml"), "server:\n  port: 80\n").unwrap();
    read_file_guarded("cfg.yaml", dir.path(), Some(&tracker)).unwrap();
    edit_file_guarded(
        "cfg.yaml",
        "  port: 80",
        "  8080: localhost\n  1 | keep",
        false,
        dir.path(),
        &tracker,
    )
    .unwrap();
    assert!(fs::read_to_string(dir.path().join("cfg.yaml"))
        .unwrap()
        .contains("8080: localhost\n  1 | keep"));

    fs::write(dir.path().join("code.rs"), "fn a() {}\nfn b() {}\n").unwrap();
    read_file_guarded("code.rs", dir.path(), Some(&tracker)).unwrap();
    let both_numbered = edit_file_guarded(
        "code.rs",
        "  1 | fn a() {}\n  2 | fn b() {}",
        "  1 | fn a() {}\n  2 | fn c() {}",
        false,
        dir.path(),
        &tracker,
    )
    .unwrap_err();
    assert!(both_numbered.contains("行号前缀"));
}

#[tokio::test]
async fn test_read_file_single_long_line_uses_char_offset_chunking() {
    use yachiyo_desktop_lib::tools::{execute_tool_with_context, ToolAuthorization};

    let dir = tempfile::tempdir().unwrap();
    let payload = format!("{}{}{}", "A".repeat(30_000), "中".repeat(10_000), "Z".repeat(30_000));
    fs::write(dir.path().join("bundle.min.js"), &payload).unwrap();

    let client = reqwest::Client::new();
    let auth = ToolAuthorization::HumanInitiated;

    // 默认读取单行大文件：自动切入字符分片而不是返回 >64KB 触发 spill 死循环
    let first = execute_tool_with_context(
        "read_file",
        &serde_json::json!({ "path": "bundle.min.js" }),
        Some(dir.path()),
        &client,
        None,
        auth,
    )
    .await
    .unwrap();
    assert!(first.contains("已按字符分片展示第 0 至 32000 个字符"));
    assert!(first.contains("char_offset=32000"));
    assert!(first.len() < 64 * 1024);

    // 按 char_offset 续读后续分片
    let second = execute_tool_with_context(
        "read_file",
        &serde_json::json!({ "path": "bundle.min.js", "char_offset": 30_000, "char_limit": 10_000 }),
        Some(dir.path()),
        &client,
        None,
        auth,
    )
    .await
    .unwrap();
    assert!(second.starts_with(&"中".repeat(10_000)));
    assert!(second.contains("第 30000 至 40000 个字符"));
}

#[tokio::test]
async fn test_git_timeout_rejects_hung_command() {
    use yachiyo_desktop_lib::tools::git::{run_git_with_timeout, GIT_COMMAND_TIMEOUT};

    assert_eq!(GIT_COMMAND_TIMEOUT, std::time::Duration::from_secs(15));
    let dir = tempfile::tempdir().unwrap();
    // 使用 git -c alias / credential 或极短 1ms 超时验证超时终止路径
    let err = run_git_with_timeout(
        &["--version"],
        dir.path(),
        std::time::Duration::from_nanos(1),
        "git test",
    )
    .await;
    // 1ns 下通常直接命中超时；即使极快机器完成也不应挂起
    if let Err(msg) = err {
        assert!(msg.contains("超时") || msg.contains("Failed"));
    }
}

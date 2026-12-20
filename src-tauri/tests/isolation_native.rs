//! 工单 01：通过真实程序的 CLI（T2）与 stdio MCP（T3）验证隔离运行。
//!
//! 只修改子进程环境；子进程只设置隔离根目录，其余宿主环境原样继承。

use regex::Regex;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

struct Sandbox {
    _temp: tempfile::TempDir,
    root: PathBuf,
    outside: PathBuf,
}

/// 带隔离标记的根目录，隔离用户目录中放好合成 Codex 技能哨兵。
fn sandbox() -> Sandbox {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    let outside = temp.path().join("outside");
    let skill = root
        .join("home")
        .join(".codex")
        .join("skills")
        .join("isolation-sentinel");
    fs::create_dir_all(&skill).unwrap();
    fs::write(root.join(MARKER), "").unwrap();
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: isolation-sentinel\ndescription: 合成哨兵\n---\n",
    )
    .unwrap();
    Sandbox {
        root,
        outside,
        _temp: temp,
    }
}

fn isolated(root: &Path) -> Command {
    let mut command = Command::new(BIN);
    command
        .env("SKILLS_MANAGER_ISOLATION_ROOT", root)
        .env_remove("SKILLS_MANAGER_DATA_DIR");
    command
}

fn run(command: &mut Command) -> (Output, String) {
    let output = command.output().expect("启动程序失败");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output, text)
}

fn absolute_paths(text: &str) -> Vec<String> {
    let pattern = if cfg!(windows) {
        r#"[A-Za-z]:\\[^\s"',]*"#
    } else {
        r#"(?:^|\s|")(/[^\s"',]+)"#
    };
    Regex::new(pattern)
        .unwrap()
        .captures_iter(text)
        .map(|c| c.get(c.len() - 1).unwrap().as_str().to_string())
        .collect()
}

fn assert_all_inside(root: &Path, text: &str) {
    let root_text = root.to_string_lossy().to_string();
    let escaped: Vec<_> = absolute_paths(text)
        .into_iter()
        .filter(|p| !p.starts_with(&root_text))
        .collect();
    assert!(
        escaped.is_empty(),
        "输出中有越出隔离根目录的路径：{escaped:#?}\n{text}"
    );
}

#[test]
fn cli_reports_only_isolated_harnesses() {
    let sb = sandbox();
    let (output, text) = run(isolated(&sb.root).arg("list-agents"));
    assert!(output.status.success(), "{text}");
    let codex = sb.root.join("home").join(".codex").join("skills");
    assert!(
        text.contains(&*codex.to_string_lossy()),
        "未识别隔离 Codex 哨兵：\n{text}"
    );
    assert!(
        text.contains(&*sb.root.join("hub").to_string_lossy()),
        "中枢不在隔离根目录：\n{text}"
    );
    assert_all_inside(&sb.root, &text);
    assert!(sb.root.join("data").join("state.json").exists() || sb.root.join("data").is_dir());
}

#[test]
fn stdio_mcp_matches_cli_and_exits_on_eof() {
    let sb = sandbox();
    let mut child = isolated(&sb.root)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut call = |request: Value| -> Value {
        writeln!(stdin, "{request}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    call(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"isolation-test","version":"0"}}}),
    );
    let response = call(
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_agents","arguments":{}}}),
    );
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let codex = sb.root.join("home").join(".codex").join("skills");
    let escaped_codex = serde_json::to_string(&codex.to_string_lossy()).unwrap();
    let escaped_codex = escaped_codex.trim_matches('"');
    assert!(
        text.contains(escaped_codex) || text.contains(&*codex.to_string_lossy()),
        "MCP 未返回隔离 Codex 哨兵：{text}"
    );
    assert_all_inside(&sb.root, &text.replace("\\\\", "\\"));

    drop(call);
    drop(stdin);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("stdin 关闭后 MCP 进程未退出");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn refuses_to_start_when_data_dir_escapes_root() {
    let sb = sandbox();
    let (output, text) = run(isolated(&sb.root)
        .env("SKILLS_MANAGER_DATA_DIR", &sb.outside)
        .arg("list-agents"));
    assert!(!output.status.success(), "越界时应拒绝启动：\n{text}");
    assert!(text.contains("隔离"), "应说明越界原因：\n{text}");
    assert!(
        text.contains(&*sb.outside.to_string_lossy()),
        "应列出越界项：\n{text}"
    );
    assert!(!sb.outside.exists(), "拒绝启动时不得写入越界位置");
    assert!(!sb.root.join("data").exists(), "拒绝启动时不得写入任何文件");
    assert!(!sb.root.join("hub").exists(), "拒绝启动时不得写入任何文件");
}

#[test]
fn refuses_relative_root() {
    let sb = sandbox();
    let cwd = sb.outside.clone();
    fs::create_dir_all(&cwd).unwrap();
    let (output, text) = run(isolated(Path::new("relative-iso"))
        .current_dir(&cwd)
        .arg("list-agents"));
    assert!(
        !output.status.success(),
        "相对路径根目录应拒绝启动：\n{text}"
    );
    assert!(text.contains("隔离"), "应说明原因：\n{text}");
    assert!(!cwd.join("relative-iso").exists(), "拒绝启动时不得创建目录");
}

#[test]
fn refuses_non_empty_root_without_marker() {
    let sb = sandbox();
    let unmarked = sb.outside.clone();
    fs::create_dir_all(&unmarked).unwrap();
    fs::write(unmarked.join("keep.txt"), "原有内容").unwrap();
    let (output, text) = run(isolated(&unmarked).arg("list-agents"));
    assert!(
        !output.status.success(),
        "无隔离标记的非空目录应拒绝启动：\n{text}"
    );
    assert!(text.contains("隔离标记"), "应说明缺少隔离标记：\n{text}");
    let names: Vec<_> = fs::read_dir(&unmarked)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(
        names,
        vec![std::ffi::OsString::from("keep.txt")],
        "不得写入任何文件"
    );
}

#[test]
fn creates_marker_for_fresh_root() {
    let sb = sandbox();
    let fresh = sb.outside.join("fresh-iso");
    let (output, text) = run(isolated(&fresh).arg("list-agents"));
    assert!(output.status.success(), "{text}");
    assert!(fresh.join(MARKER).exists(), "新建的隔离根目录应带隔离标记");
}

#[test]
fn clean_removes_only_marked_root() {
    let sb = sandbox();
    let unmarked = sb.outside.join("unmarked");
    fs::create_dir_all(&unmarked).unwrap();
    fs::write(unmarked.join("keep.txt"), "原有内容").unwrap();

    // 清理命令本身也在另一个隔离根目录中运行，确保实现缺失时同样不触碰真实数据。
    let runner = sb.outside.join("clean-runner");
    let (output, text) =
        run(isolated(&runner).args(["isolation-clean", &unmarked.to_string_lossy()]));
    assert!(!output.status.success(), "无隔离标记时应拒绝清理：\n{text}");
    assert!(text.contains("隔离标记"), "应说明原因：\n{text}");
    assert!(
        unmarked.join("keep.txt").exists(),
        "拒绝清理时不得删除任何文件"
    );

    let (output, text) =
        run(isolated(&runner).args(["isolation-clean", &sb.root.to_string_lossy()]));
    assert!(output.status.success(), "{text}");
    assert!(!sb.root.exists(), "带隔离标记的根目录应被删除");
}

#[test]
fn refuses_saved_harness_paths_outside_root() {
    let sb = sandbox();
    let outside_skills = sb.outside.join("real-like-skills");
    let outside_mcp = sb.outside.join("real-like-mcp.json");
    fs::create_dir_all(sb.root.join("data")).unwrap();
    let state = json!({
        "agents": [{
            "id": "custom:outside",
            "name": "Outside",
            "type": "custom",
            "skillsPath": outside_skills,
            "adapterConfig": { "mcpConfigPath": outside_mcp, "mcpFormat": "claude" }
        }]
    });
    fs::write(sb.root.join("data").join("state.json"), state.to_string()).unwrap();

    let (output, text) = run(isolated(&sb.root).arg("list-agents"));
    assert!(
        !output.status.success(),
        "已保存的越界路径应拒绝启动：\n{text}"
    );
    assert!(text.contains("隔离"), "应说明原因：\n{text}");
    assert!(
        text.contains(&*outside_skills.to_string_lossy()),
        "应列出越界的技能目录：\n{text}"
    );
    assert!(
        text.contains(&*outside_mcp.to_string_lossy()),
        "应列出越界的 MCP 配置：\n{text}"
    );
    assert!(!sb.outside.exists(), "拒绝启动时不得写入越界位置");
}

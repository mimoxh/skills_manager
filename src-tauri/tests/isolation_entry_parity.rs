//! 工单 01：stdio MCP 返回的 Harness 列表必须与同一隔离实例的 CLI 一致。
//!
//! 测试只识别隔离用户目录中的合成哨兵，不读写真实用户目录。

use regex::Regex;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn write_sentinel(home: &Path, dir: &str, name: &str) {
    let skill = home.join(dir).join(name);
    fs::create_dir_all(&skill).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: 合成哨兵\n---\n"),
    )
    .unwrap();
}

#[test]
fn stdio_mcp_lists_same_harnesses_as_cli() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    let home = root.join("home");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join(".skills-manager-isolation"), "").unwrap();
    for (dir, name) in [
        (".codex/skills", "codex-sentinel"),
        (".claude/skills", "claude-code-sentinel"),
        (".cursor/skills", "cursor-sentinel"),
        (".trae/skills", "trae-sentinel"),
    ] {
        write_sentinel(&home, dir, name);
    }

    let cli_output = Command::new(env!("CARGO_BIN_EXE_skill-sync-manager"))
        .arg("list-agents")
        .env("SKILLS_MANAGER_ISOLATION_ROOT", &root)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .output()
        .expect("启动 CLI 失败");
    let cli_text = format!(
        "{}{}",
        String::from_utf8_lossy(&cli_output.stdout),
        String::from_utf8_lossy(&cli_output.stderr)
    );
    assert!(cli_output.status.success(), "CLI 失败：\n{cli_text}");
    let count = Regex::new(r"共 (\d+) 个")
        .unwrap()
        .captures(&cli_text)
        .and_then(|captures| captures.get(1))
        .and_then(|value| value.as_str().parse::<usize>().ok())
        .expect("CLI 输出缺少 Harness 数量");

    let mut child = Command::new(env!("CARGO_BIN_EXE_skill-sync-manager"))
        .arg("mcp")
        .env("SKILLS_MANAGER_ISOLATION_ROOT", &root)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("启动 MCP 失败");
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
        .expect("MCP list_agents 未返回文本");
    let agents: Vec<Value> =
        serde_json::from_str(text).expect("MCP list_agents 文本不是 JSON 数组");

    assert_eq!(
        count,
        agents.len(),
        "CLI 与 MCP 的 Harness 数量不一致\nCLI:\n{cli_text}\nMCP:\n{text}"
    );
    for agent in &agents {
        let id = agent["id"].as_str().unwrap_or_default();
        let skills_path = agent["skillsPath"].as_str().unwrap_or_default();
        assert!(
            cli_text.lines().any(|line| line.contains(id) && line.contains(skills_path)),
            "CLI 中不存在与 MCP 相同的 Harness：id={id} skillsPath={skills_path}\nCLI:\n{cli_text}\nMCP:\n{text}"
        );
    }
    for expected in [
        home.join(".codex").join("skills"),
        home.join(".claude").join("skills"),
        home.join(".cursor").join("skills"),
        home.join(".trae").join("skills"),
        root.join("hub"),
    ] {
        let expected = expected.to_string_lossy().to_string();
        assert!(
            agents
                .iter()
                .any(|agent| agent["skillsPath"].as_str() == Some(expected.as_str())),
            "MCP 缺少 Harness 路径 {expected}：\n{text}"
        );
    }
    for agent in &agents {
        let skills_path = PathBuf::from(agent["skillsPath"].as_str().unwrap_or_default());
        assert!(
            skills_path.starts_with(&root),
            "MCP Harness 路径越出隔离根目录：{}\n{text}",
            skills_path.display()
        );
    }

    drop(call);
    drop(stdin);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "MCP 进程退出状态失败：{status}");
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("stdin 关闭后 MCP 进程未退出");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

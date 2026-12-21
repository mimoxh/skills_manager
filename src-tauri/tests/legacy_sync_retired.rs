//! 工单 26：资源库初始化后，旧版同步入口必须拒绝且绝不读写旧版远端。

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const SENTINEL_MD: &str = "---\nname: sentinel\ndescription: 合成哨兵\n---\n";

fn counting_listener() -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let counter = count.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(mut stream) => {
                    counter.fetch_add(1, Ordering::SeqCst);
                    let _ = stream.write_all(
                        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    let _ = stream.flush();
                }
                Err(_) => break,
            }
        }
    });
    (port, count)
}

struct Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

fn migrated_library(root: &Path) {
    let library = root.join("data").join("library");
    fs::create_dir_all(&library).unwrap();
    fs::write(
        library.join("library.json"),
        r#"{"formatVersion":1,"createdAt":"2026-01-01T00:00:00Z","migration":null,"categories":[],"skills":[]}"#,
    )
    .unwrap();
}

fn fixture(name: &str, sync_config: Value) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join(name);
    fs::create_dir_all(iso.join("data")).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    migrated_library(&iso);
    let sentinel = iso.join("hub/sentinel");
    fs::create_dir_all(&sentinel).unwrap();
    fs::write(sentinel.join("SKILL.md"), SENTINEL_MD).unwrap();
    let state = json!({
        "syncConfig": sync_config,
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_string_pretty(&state).unwrap(),
    )
    .unwrap();
    Fixture { _temp: temp, iso }
}

fn local_fixture(name: &str) -> Fixture {
    let fix = fixture(
        name,
        json!({
            "enabled": true,
            "endpoint": "",
            "bucket": "skills",
            "region": "us-east-1",
            "pathStyle": true,
            "accessKeyId": "",
            "pollSecs": 3600,
            "encrypt": false,
        }),
    );
    let state_path = fix.iso.join("data/state.json");
    let mut state: Value = serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
    state["syncConfig"]["endpoint"] =
        json!(format!("local://{}", fix.iso.join("remote").display()));
    fs::write(state_path, serde_json::to_string_pretty(&state).unwrap()).unwrap();
    fix
}

fn run(args: &[&str], iso: &Path) -> Output {
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .output()
        .expect("启动程序失败")
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                out.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    fs::read(&path).unwrap(),
                );
            }
        }
    }
    out
}

fn assert_cli_refused_and_untouched(output: &Output, iso: &Path) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "资源库初始化后旧版 sync 应非零退出\nstdout:{stdout}\nstderr:{stderr}"
    );
    assert!(
        stderr.contains("旧版同步已停用"),
        "stderr 应说明旧版同步已停用：{stderr}"
    );
    assert!(
        stderr.contains("library-sync"),
        "stderr 应指向新版 library-sync：{stderr}"
    );
    assert!(
        !stdout.contains("正在触发多设备云同步"),
        "拒绝路径不得先打印开始同步：{stdout}"
    );
    assert!(
        !iso.join("remote").exists(),
        "旧版本地远端目录不得被创建或触碰"
    );
}

#[test]
fn cli_sync_is_refused_after_library_init_and_never_touches_legacy_remote() {
    let fix = local_fixture("iso-local");
    let library_before = snapshot(&fix.iso.join("data/library"));
    let hub_before = snapshot(&fix.iso.join("hub"));
    let output = run(&["sync"], &fix.iso);
    assert_cli_refused_and_untouched(&output, &fix.iso);
    assert_eq!(
        snapshot(&fix.iso.join("data/library")),
        library_before,
        "被拒绝的旧版 sync 不得改写资源库"
    );
    assert_eq!(
        snapshot(&fix.iso.join("hub")),
        hub_before,
        "被拒绝的旧版 sync 不得改写旧中枢"
    );

    let (port, connections) = counting_listener();
    let fix_s3 = fixture(
        "iso-s3",
        json!({
            "enabled": true,
            "endpoint": format!("http://127.0.0.1:{port}"),
            "bucket": "skills",
            "region": "us-east-1",
            "pathStyle": true,
            "accessKeyId": "SYNTHETICAK",
            "pollSecs": 3600,
            "encrypt": false,
        }),
    );
    fs::create_dir_all(fix_s3.iso.join("secrets")).unwrap();
    fs::write(
        fix_s3.iso.join("secrets/secrets.json"),
        serde_json::to_string_pretty(&json!({"s3-secret": "synthetic-secret-key"})).unwrap(),
    )
    .unwrap();
    let output = run(&["sync"], &fix_s3.iso);
    assert!(
        !output.status.success(),
        "S3 变体旧版 sync 应非零退出：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        connections.load(Ordering::SeqCst),
        0,
        "资源库初始化后旧版 sync 不得连接 S3 endpoint"
    );
}

fn mcp_call(iso: &Path, request: &Value) -> Value {
    let mut child = Command::new(BIN)
        .arg("mcp")
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("启动 MCP 失败");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut exchange = |request: Value| -> Value {
        writeln!(stdin, "{request}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("MCP 响应不是 JSON：{e}\n{line}"))
    };
    let initialize = exchange(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"legacy-sync-retired-test","version":"0"}}}),
    );
    assert!(
        initialize.get("result").is_some(),
        "MCP 初始化失败：{initialize}"
    );
    let response = exchange(request.clone());
    drop(stdin);
    let status = child.wait().expect("等待 MCP 退出失败");
    assert!(status.success(), "MCP 进程退出状态失败：{status}");
    response
}

#[test]
fn mcp_tool_list_says_the_legacy_sync_is_retired() {
    let fix = local_fixture("iso-mcp-list");
    let response = mcp_call(
        &fix.iso,
        &json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    );
    let tools = response["result"]["tools"].as_array().unwrap();
    let sync = tools
        .iter()
        .find(|tool| tool["name"] == json!("sync_skills"));
    if let Some(tool) = sync {
        let text = tool["description"].as_str().unwrap();
        assert!(
            text.contains("已停用") && text.contains("library-sync") && !text.contains("立即触发"),
            "外部 Agent 按说明选工具，停用的旧同步不能写成可用：{text}"
        );
    }
}

#[test]
fn mcp_sync_skills_returns_is_error_and_never_touches_legacy_remote() {
    let fix = local_fixture("iso-mcp");
    let response = mcp_call(
        &fix.iso,
        &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"sync_skills","arguments":{}}}),
    );
    assert!(
        response.get("error").is_none(),
        "sync_skills 拒绝应是工具 result，不应是 JSON-RPC error：{response}"
    );
    assert_eq!(
        response["result"]["isError"],
        json!(true),
        "sync_skills 应返回 isError=true：{response}"
    );
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        text.contains("旧版同步已停用"),
        "工具文本应说明旧版同步已停用：{text}"
    );
    assert!(
        text.contains("library-sync"),
        "工具文本应指向新版 library-sync：{text}"
    );
    assert!(
        !fix.iso.join("remote").exists(),
        "旧版本地远端目录不得被创建或触碰"
    );
}

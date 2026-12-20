//! 工单 01：隔离实例不得使用状态文件中保存的、位于隔离根目录之外的本地同步目录。
//!
//! 测试只把同步目录指向同一临时目录下的越界诱饵位置，并通过真实 CLI 验证启动拒绝；
//! 不访问网络、不触碰真实用户目录或钥匙串。

use serde_json::json;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{fs, process::Command};
#[cfg(unix)]
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

#[cfg(unix)]
fn plaintext_device_manifests(devices: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(devices) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|path| fs::read_to_string(path).ok())
        .filter(|content| serde_json::from_str::<serde_json::Value>(content).is_ok())
        .collect()
}


/// 已迁移前置（#6）：写入全新安装形状的空资源库，使迁移守卫放行普通命令；本文件的断言不依赖迁移状态。
fn migrated_library(root: &std::path::Path) {
    let library = root.join("data").join("library");
    fs::create_dir_all(&library).unwrap();
    fs::write(
        library.join("library.json"),
        r#"{"formatVersion":1,"createdAt":"2026-01-01T00:00:00Z","migration":null,"categories":[],"skills":[]}"#,
    )
    .unwrap();
}

#[test]
fn refuses_saved_sync_folder_outside_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    let outside = temp.path().join("outside");
    let folder = outside.join("sync-folder");
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join(".skills-manager-isolation"), "").unwrap();

    let state = json!({
        "syncConfig": {
            "enabled": true,
            "endpoint": format!("local://{}", folder.display()),
            "bucket": "skills",
            "region": "us-east-1",
            "pathStyle": true,
            "accessKeyId": "",
            "pollSecs": 3600,
            "encrypt": false,
        }
    });
    fs::write(
        root.join("data").join("state.json"),
        serde_json::to_string_pretty(&state).unwrap(),
    )
    .unwrap();
    migrated_library(&root);

    let output = Command::new(env!("CARGO_BIN_EXE_skill-sync-manager"))
        .arg("list-agents")
        .env("SKILLS_MANAGER_ISOLATION_ROOT", &root)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .output()
        .expect("启动程序失败");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    assert!(!output.status.success(), "越界同步目录应拒绝启动：\n{text}");
    assert!(text.contains("隔离"), "应说明隔离拒绝原因：\n{text}");
    assert!(
        text.contains(&*folder.to_string_lossy()),
        "应列出越界同步目录：\n{text}"
    );
    assert!(!folder.exists(), "拒绝启动时不得写入越界的同步目录");
}

#[cfg(unix)]
#[test]
fn sync_watcher_follows_isolated_hub_and_leaves_nothing_running() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    let folder = root.join("sync-folder");
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join(".skills-manager-isolation"), "").unwrap();

    let state = json!({
        "syncConfig": {
            "enabled": true,
            "endpoint": format!("local://{}", folder.display()),
            "bucket": "skills",
            "region": "us-east-1",
            "pathStyle": true,
            "accessKeyId": "",
            "pollSecs": 3600,
            "encrypt": false,
        }
    });
    fs::write(
        root.join("data").join("state.json"),
        serde_json::to_string_pretty(&state).unwrap(),
    )
    .unwrap();
    migrated_library(&root);

    let mut command = Command::new(env!("CARGO_BIN_EXE_skill-sync-manager"));
    command
        .arg("mcp")
        .env("SKILLS_MANAGER_ISOLATION_ROOT", &root)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command.process_group(0);
    let mut child = command.spawn().expect("启动 MCP 失败");
    let pid = child.id();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"isolation-test","version":"0"}}})
    )
    .unwrap();
    stdin.flush().unwrap();
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let initialize: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert!(initialize.get("result").is_some(), "MCP 初始化失败：{line}");

    let devices = folder.join("skills").join("devices");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if !plaintext_device_manifests(&devices).is_empty() {
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("启动后的首次同步未写入明文设备清单");
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    std::thread::sleep(Duration::from_secs(4));
    let sentinel = root.join("hub").join("watch-sentinel");
    fs::create_dir_all(&sentinel).unwrap();
    fs::write(
        sentinel.join("SKILL.md"),
        "---\nname: watch-sentinel\ndescription: 合成哨兵\n---\n",
    )
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if plaintext_device_manifests(&devices)
            .iter()
            .any(|content| content.contains("watch-sentinel"))
        {
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("隔离中枢的改动应经文件监听触发同步");
        }
        std::thread::sleep(Duration::from_millis(200));
    }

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

    let pgrep = Command::new("pgrep")
        .arg("-g")
        .arg(pid.to_string())
        .output()
        .expect("无法执行 pgrep");
    assert!(
        !pgrep.status.success(),
        "进程退出后不得留下后台进程：{}",
        String::from_utf8_lossy(&pgrep.stdout)
    );

    let entries: Vec<_> = fs::read_dir(temp.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(
        entries,
        vec![std::ffi::OsString::from("iso")],
        "临时目录内不得有隔离根目录之外的文件"
    );
}

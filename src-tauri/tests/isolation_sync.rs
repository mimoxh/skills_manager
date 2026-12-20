//! 工单 01：隔离实例不得使用状态文件中保存的、位于隔离根目录之外的本地同步目录。
//!
//! 测试只把同步目录指向同一临时目录下的越界诱饵位置，并通过真实 CLI 验证启动拒绝；
//! 不访问网络、不触碰真实用户目录或钥匙串。

use serde_json::json;
use std::{fs, process::Command};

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

    assert!(
        !output.status.success(),
        "越界同步目录应拒绝启动：\n{text}"
    );
    assert!(text.contains("隔离"), "应说明隔离拒绝原因：\n{text}");
    assert!(
        text.contains(&*folder.to_string_lossy()),
        "应列出越界同步目录：\n{text}"
    );
    assert!(!folder.exists(), "拒绝启动时不得写入越界的同步目录");
}

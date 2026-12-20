//! 工单 01：隔离根目录校验与进入隔离后的子进程环境。
//!
//! 校验只做路径比较；进入隔离只写临时目录。本文件只有一个测试，修改进程环境不影响其他测试。

use skill_sync_manager_lib::isolation;
use std::path::PathBuf;

#[test]
fn guard_rejects_overlap_and_entering_confines_child_env() {
    let real_home = dirs::home_dir().expect("需要真实用户目录作为比较基准");

    for (label, candidate) in [
        ("真实用户目录", real_home.clone()),
        (
            "真实用户目录的上级",
            real_home.parent().unwrap().to_path_buf(),
        ),
        ("真实 Codex 目录内", real_home.join(".codex").join("iso")),
        ("真实 Claude 目录内", real_home.join(".claude").join("iso")),
        ("真实 .agents 目录内", real_home.join(".agents").join("iso")),
        (
            "含上级跳转",
            std::env::temp_dir().join("a").join("..").join(".."),
        ),
        ("相对路径", PathBuf::from("relative-iso")),
    ] {
        let result = isolation::validate_root(&candidate);
        assert!(result.is_err(), "{label} 应被拒绝：{}", candidate.display());
        assert!(
            result.unwrap_err().to_string().contains("隔离"),
            "{label} 的拒绝原因应提到隔离"
        );
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    isolation::validate_root(&root).expect("临时目录应可作为隔离根目录");

    std::env::set_var(isolation::ISOLATION_ROOT_ENV, &root);
    std::env::remove_var("SKILLS_MANAGER_DATA_DIR");
    let entered = isolation::enter_from_env().expect("应能进入隔离模式");
    assert_eq!(entered.as_deref(), Some(root.as_path()));

    // 子进程（git、真实 Harness）继承的环境也必须指向隔离根目录。
    let home = root.join("home");
    for name in ["HOME", "USERPROFILE"] {
        assert_eq!(
            std::env::var_os(name).map(PathBuf::from),
            Some(home.clone()),
            "{name}"
        );
    }
    assert!(
        std::env::temp_dir().starts_with(&root),
        "临时目录应在隔离根目录内"
    );
    if cfg!(windows) {
        for name in ["APPDATA", "LOCALAPPDATA"] {
            let value = PathBuf::from(std::env::var_os(name).unwrap());
            assert!(value.starts_with(&home), "{name} 应在隔离用户目录内");
        }
    }
    for dir in ["home", "data", "hub", "tmp", "secrets"] {
        assert!(root.join(dir).is_dir(), "缺少隔离子目录 {dir}");
    }

    // 桌面 WebView 配置目录默认走系统已知文件夹，不受环境变量影响，必须显式放进隔离根目录。
    let webview = isolation::webview_data_dir().expect("隔离时必须指定 WebView 数据目录");
    // WebView2 运行时以该环境变量为准覆盖应用传入的目录，作为第二道保护，子进程同样继承。
    assert_eq!(
        std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").map(PathBuf::from),
        Some(webview.clone()),
        "隔离时 WebView2 用户数据目录环境变量应指向隔离根目录"
    );
    assert!(
        webview.starts_with(&root),
        "WebView 数据目录应在隔离根目录内：{}",
        webview.display()
    );
}

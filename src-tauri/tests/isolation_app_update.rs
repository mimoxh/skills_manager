//! 工单 01：隔离实例不检查、不安装自更新，也不清理程序旁的旧文件。
//!
//! 只在构建目录中放一个合成的旧程序文件；检查更新在实现缺失时只会读取公开发布信息。

use skill_sync_manager_lib::{app_update, isolation};
use std::{fs, time::Duration};

#[test]
fn isolated_instance_never_touches_self_update() {
    let temp = tempfile::tempdir().unwrap();
    std::env::set_var(isolation::ISOLATION_ROOT_ENV, temp.path().join("iso"));
    std::env::remove_var("SKILLS_MANAGER_DATA_DIR");
    isolation::enter_from_env().unwrap();

    let exe = std::env::current_exe().unwrap();
    let stem = exe.file_stem().unwrap().to_string_lossy().to_string();
    let leftover = exe.with_file_name(format!("{stem}.old.exe"));
    fs::write(&leftover, "合成旧程序").unwrap();

    app_update::cleanup_previous_update();
    std::thread::sleep(Duration::from_millis(1500));
    let survived = leftover.exists();
    let _ = fs::remove_file(&leftover);
    assert!(survived, "隔离模式下不得清理程序旁的文件");

    let check = app_update::check_app_update();
    assert!(
        matches!(&check, Err(e) if e.to_string().contains("隔离")),
        "隔离模式下不得检查更新：{:?}",
        check.map(|info| info.latest_version)
    );
    let install = app_update::install_app_update();
    assert!(
        matches!(&install, Err(e) if e.to_string().contains("隔离")),
        "隔离模式下不得安装更新：{:?}",
        install.map(|result| result.version)
    );
}

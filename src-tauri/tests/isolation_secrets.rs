//! 工单 01：隔离实例的机密只写入隔离根目录，不调用系统钥匙串。
//!
//! 红灯只取编译失败：在实现之前运行行为断言会把测试口令写进真实钥匙串，违反隔离要求。

use skill_sync_manager_lib::{isolation, models::SyncConfig, service::AppService, sync::secrets};
use std::fs;

#[test]
fn isolated_secrets_live_inside_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    std::env::set_var(isolation::ISOLATION_ROOT_ENV, &root);
    std::env::remove_var("SKILLS_MANAGER_DATA_DIR");
    isolation::enter_from_env().unwrap();

    // 先确认选中的是隔离存储，再做任何写入。
    let store = secrets::default_secret_store();
    assert_eq!(
        store.location(),
        Some(root.join("secrets")),
        "隔离时必须使用隔离根目录内的机密存储"
    );

    let service = AppService::new().unwrap();
    service
        .sync_set_config(
            SyncConfig::default(),
            Some("synthetic-secret".into()),
            Some("synthetic-pass".into()),
        )
        .unwrap();

    let files: Vec<_> = fs::read_dir(root.join("secrets")).unwrap().collect();
    assert!(!files.is_empty(), "机密应写入隔离根目录");
    let reopened = secrets::default_secret_store();
    let stored: Vec<_> = [secrets::SECRET_ACCESS_KEY, secrets::ENCRYPT_PASSWORD]
        .iter()
        .filter_map(|key| reopened.get(key).unwrap())
        .collect();
    assert_eq!(
        stored,
        vec!["synthetic-secret".to_string(), "synthetic-pass".to_string()]
    );

    service
        .sync_set_config(
            SyncConfig::default(),
            Some(String::new()),
            Some(String::new()),
        )
        .unwrap();
    assert_eq!(
        reopened.get(secrets::SECRET_ACCESS_KEY).unwrap(),
        None,
        "清除后不应残留"
    );
}

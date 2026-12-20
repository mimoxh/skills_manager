//! 工单 01「原生应用隔离运行」验收测试。
//!
//! 每个测试文件是独立的测试进程；这里只有一个测试，修改进程环境变量不会影响其他测试。
//! 只做路径解析，不读写隔离根目录之外的任何位置。

use skill_sync_manager_lib::{adapter, models::AgentType, skill_scan, store, util};
use std::{fs, path::PathBuf};

const PRESETS: [AgentType; 7] = [
    AgentType::Codex,
    AgentType::Claude,
    AgentType::ClaudeCode,
    AgentType::Cursor,
    AgentType::Trae,
    AgentType::OpenCode,
    AgentType::CherryStudio,
];

#[test]
fn every_host_path_resolves_inside_isolation_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    let home = root.join("home");

    // 合成哨兵：隔离用户目录中的 Codex 技能与技能锁文件。
    fs::write(root.join(".skills-manager-isolation"), "").unwrap();
    let sentinel_skill = home
        .join(".codex")
        .join("skills")
        .join("isolation-sentinel");
    fs::create_dir_all(&sentinel_skill).unwrap();
    fs::write(
        sentinel_skill.join("SKILL.md"),
        "---\nname: isolation-sentinel\n---\n",
    )
    .unwrap();
    fs::create_dir_all(home.join(".agents")).unwrap();
    fs::write(
        home.join(".agents").join(".skill-lock.json"),
        "{\"skills\":{}}",
    )
    .unwrap();

    // 旧版能用的全部环境覆盖都指向隔离根目录，再加上隔离根目录本身。
    std::env::set_var("SKILLS_MANAGER_ISOLATION_ROOT", &root);
    std::env::remove_var("SKILLS_MANAGER_DATA_DIR");
    std::env::set_var("HOME", &home);
    std::env::set_var("USERPROFILE", &home);
    std::env::set_var("APPDATA", home.join("AppData").join("Roaming"));
    std::env::set_var("LOCALAPPDATA", home.join("AppData").join("Local"));
    std::env::set_var("XDG_CONFIG_HOME", home.join(".config"));

    let mut paths: Vec<(String, Option<PathBuf>)> = vec![
        ("数据目录".into(), Some(store::resolve_data_dir_from(None))),
        ("技能中枢".into(), util::program_skills_path().ok()),
        ("技能锁".into(), skill_scan::skill_lock_path()),
    ];
    for preset in PRESETS {
        paths.push((
            format!("{} 技能目录", preset.as_str()),
            adapter::default_skills_path(&preset),
        ));
    }

    let escaped: Vec<_> = paths
        .iter()
        .filter(|(_, path)| !path.as_ref().is_some_and(|p| p.starts_with(&root)))
        .collect();
    assert!(
        escaped.is_empty(),
        "以下宿主路径越出隔离根目录 {}：{escaped:#?}",
        root.display()
    );

    // 隔离实例必须看到哨兵所在的 Codex 目录和锁文件。
    assert_eq!(
        adapter::default_skills_path(&AgentType::Codex),
        Some(home.join(".codex").join("skills"))
    );
    assert_eq!(
        skill_scan::skill_lock_path(),
        Some(home.join(".agents").join(".skill-lock.json"))
    );
}

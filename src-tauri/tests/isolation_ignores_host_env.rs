//! 工单 01：只设置隔离根目录就足够隔离，宿主环境变量指向别处时也不越界。
//!
//! 宿主环境变量全部指向同一临时目录下、隔离根目录之外的诱饵目录，
//! 因此即使实现缺失也只会落到诱饵目录，不会触碰真实用户数据。

use skill_sync_manager_lib::{
    adapter::{self, AgentAdapter, DirectoryAdapter},
    mcp_adapter::McpAdapter,
    mcp_claude::ClaudeMcpAdapter,
    mcp_codex::CodexMcpAdapter,
    mcp_opencode::OpenCodeMcpAdapter,
    mcp_trae::TraeMcpAdapter,
    models::{AgentProfile, AgentType},
};
use std::{fs, path::PathBuf};

fn profile(agent_type: AgentType) -> AgentProfile {
    AgentProfile {
        id: format!("{}:test", agent_type.as_str()),
        name: agent_type.as_str().to_string(),
        agent_type,
        skills_path: String::new(),
        adapter_config: None,
        user_tags: Vec::new(),
        supports_universal: false,
    }
}

#[test]
fn isolation_root_alone_confines_every_host_path() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    let decoy = temp.path().join("decoy");
    let home = root.join("home");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join(".skills-manager-isolation"), "").unwrap();

    // 合成哨兵：隔离用户目录中的 Claude Desktop Cowork 插件（Windows 本地应用数据下）。
    let plugin = home
        .join("AppData")
        .join("Local")
        .join("Claude-3p")
        .join("local-agent-mode-sessions")
        .join("skills-plugin")
        .join("workspace-a")
        .join("plugin-a");
    fs::create_dir_all(plugin.join("skills")).unwrap();
    fs::create_dir_all(plugin.join(".claude-plugin")).unwrap();
    fs::write(plugin.join("manifest.json"), "{}").unwrap();
    fs::write(plugin.join(".claude-plugin").join("plugin.json"), "{}").unwrap();

    std::env::set_var("SKILLS_MANAGER_ISOLATION_ROOT", &root);
    std::env::remove_var("SKILLS_MANAGER_DATA_DIR");
    for (name, sub) in [
        ("HOME", "home"),
        ("USERPROFILE", "home"),
        ("APPDATA", "roaming"),
        ("LOCALAPPDATA", "local"),
        ("XDG_CONFIG_HOME", "xdg"),
    ] {
        std::env::set_var(name, decoy.join(sub));
    }

    let mut paths: Vec<(String, Option<PathBuf>)> = Vec::new();
    for preset in [
        AgentType::Codex,
        AgentType::Claude,
        AgentType::ClaudeCode,
        AgentType::Cursor,
        AgentType::Trae,
        AgentType::OpenCode,
        AgentType::CherryStudio,
    ] {
        paths.push((
            format!("{} 技能目录", preset.as_str()),
            adapter::default_skills_path(&preset),
        ));
    }
    let mcp: [(&str, &dyn McpAdapter, AgentType); 4] = [
        (
            "claudeCode MCP 配置",
            &ClaudeMcpAdapter,
            AgentType::ClaudeCode,
        ),
        ("codex MCP 配置", &CodexMcpAdapter, AgentType::Codex),
        (
            "opencode MCP 配置",
            &OpenCodeMcpAdapter,
            AgentType::OpenCode,
        ),
        ("trae MCP 配置", &TraeMcpAdapter, AgentType::Trae),
    ];
    for (label, adapter, agent_type) in mcp {
        paths.push((
            label.to_string(),
            adapter.config_path(&profile(agent_type)).ok(),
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

    let cowork = DirectoryAdapter::new(AgentType::ClaudeCowork).detect();
    if cfg!(windows) {
        assert_eq!(
            cowork.len(),
            1,
            "应只识别隔离用户目录中的 Cowork 哨兵：{cowork:#?}"
        );
        assert!(PathBuf::from(&cowork[0].skills_path).starts_with(&root));
    } else {
        assert!(cowork.is_empty(), "非 Windows 不应识别 Cowork：{cowork:#?}");
    }
}

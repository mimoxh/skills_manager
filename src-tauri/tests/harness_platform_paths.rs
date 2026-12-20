//! 工单 #13：Windows 与 macOS 各自使用正确的默认目录。
//!
//! 纯路径计算（不访问文件系统），因此能在任一主机上同时断言两个平台的规则；
//! Windows 真机上的实测另列为 Windows 待验。

use skill_sync_manager_lib::harness::{preset_locations, PlatformRoots, PresetLocation};
use std::path::{Path, PathBuf};

fn roots(xdg_config_home: Option<PathBuf>) -> PlatformRoots {
    let home = PathBuf::from("/synthetic-home");
    PlatformRoots {
        roaming_app_data: Some(home.join("AppData").join("Roaming")),
        local_app_data: Some(home.join("AppData").join("Local")),
        app_support: Some(home.join("Library").join("Application Support")),
        home,
        xdg_config_home,
    }
}

fn find<'a>(locations: &'a [PresetLocation], kind: &str) -> &'a PresetLocation {
    locations
        .iter()
        .find(|l| l.agent_type.as_str() == kind)
        .unwrap_or_else(|| panic!("缺少预设 {kind}"))
}

fn assert_location(
    locations: &[PresetLocation],
    os: &str,
    kind: &str,
    trace: &Path,
    skills: Option<PathBuf>,
    mcp: Option<PathBuf>,
) {
    let location = find(locations, kind);
    assert!(
        location.traces.iter().any(|t| t == trace),
        "{os} {kind} 应以 {} 为安装痕迹：{:?}",
        trace.display(),
        location.traces
    );
    assert_eq!(location.skills_path, skills, "{os} {kind} 默认技能目录");
    assert_eq!(location.mcp_config_path, mcp, "{os} {kind} MCP 配置位置");
}

#[test]
fn windows_uses_appdata_and_macos_uses_application_support() {
    let roots = roots(None);
    let home = roots.home.clone();
    let roaming = home.join("AppData").join("Roaming");
    let local = home.join("AppData").join("Local");
    let support = home.join("Library").join("Application Support");

    for (os, appdata, localdata, foreign) in [
        ("windows", &roaming, &local, home.join("Library")),
        ("macos", &support, &support, home.join("AppData")),
    ] {
        let locations = preset_locations(os, &roots);
        assert_eq!(locations.len(), 8, "{os} 应有 8 个预设");

        assert_location(
            &locations,
            os,
            "codex",
            &home.join(".codex"),
            Some(home.join(".codex").join("skills")),
            Some(home.join(".codex").join("config.toml")),
        );
        assert_location(
            &locations,
            os,
            "claude",
            &appdata.join("Claude"),
            Some(appdata.join("Claude").join("skills")),
            Some(appdata.join("Claude").join("claude_desktop_config.json")),
        );
        assert_location(
            &locations,
            os,
            "claudeCode",
            &home.join(".claude"),
            Some(home.join(".claude").join("skills")),
            Some(home.join(".claude.json")),
        );
        assert_location(
            &locations,
            os,
            "claudeCowork",
            &localdata
                .join("Claude-3p")
                .join("local-agent-mode-sessions"),
            None,
            None,
        );
        assert_location(
            &locations,
            os,
            "cursor",
            &home.join(".cursor"),
            Some(home.join(".cursor").join("skills")),
            Some(home.join(".cursor").join("mcp.json")),
        );
        assert_location(
            &locations,
            os,
            "trae",
            &home.join(".trae"),
            Some(home.join(".trae").join("skills")),
            Some(appdata.join("Trae").join("User").join("mcp.json")),
        );
        assert_location(
            &locations,
            os,
            "opencode",
            &home.join(".config").join("opencode"),
            Some(home.join(".config").join("opencode").join("skills")),
            Some(home.join(".config").join("opencode").join("opencode.json")),
        );
        assert_location(
            &locations,
            os,
            "cherryStudio",
            &appdata.join("CherryStudio"),
            Some(appdata.join("CherryStudio").join("Data").join("Skills")),
            None,
        );

        // 平台目录互不串用：Windows 不落到 Library，macOS 不落到 AppData。
        for location in &locations {
            let paths = location
                .traces
                .iter()
                .chain(location.skills_path.iter())
                .chain(location.mcp_config_path.iter());
            for path in paths {
                assert!(
                    !path.starts_with(&foreign),
                    "{os} {} 不应使用另一平台的目录：{}",
                    location.agent_type.as_str(),
                    path.display()
                );
            }
        }
    }
}

#[test]
fn opencode_follows_xdg_config_home_on_both_platforms() {
    let xdg = PathBuf::from("/synthetic-xdg");
    let roots = roots(Some(xdg.clone()));
    for os in ["windows", "macos"] {
        let locations = preset_locations(os, &roots);
        let opencode = find(&locations, "opencode");
        assert_eq!(
            opencode.skills_path,
            Some(xdg.join("opencode").join("skills")),
            "{os}"
        );
        assert_eq!(
            opencode.mcp_config_path,
            Some(xdg.join("opencode").join("opencode.json")),
            "{os}"
        );
    }
}

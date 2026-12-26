//! 工单 #13：Windows 与 macOS 各自使用正确的默认目录。
//!
//! 纯路径计算（不访问文件系统），因此能在任一主机上同时断言两个平台的规则；
//! Windows 真机上的实测另列为 Windows 待验。

use skill_sync_manager_lib::harness::{
    preset_locations, Access, InstallStrategy, PlatformRoots, PresetLocation, RootKind,
};
use std::path::{Path, PathBuf};

fn roots(xdg_config_home: Option<PathBuf>) -> PlatformRoots {
    let home = PathBuf::from("/synthetic-home");
    PlatformRoots {
        roaming_app_data: Some(home.join("AppData").join("Roaming")),
        local_app_data: Some(home.join("AppData").join("Local")),
        app_support: Some(home.join("Library").join("Application Support")),
        home,
        xdg_config_home,
        ..PlatformRoots::default()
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
        assert_eq!(locations.len(), 19, "{os} 应有 19 个预设");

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

/// 某个工具按优先级读取的目录：（路径，类别）。
fn reads(location: &PresetLocation) -> Vec<(PathBuf, RootKind)> {
    location
        .read_roots
        .iter()
        .map(|root| (root.path.clone(), root.kind))
        .collect()
}

#[test]
fn every_harness_declares_where_it_reads_and_where_it_installs() {
    let roots = roots(None);
    let home = roots.home.clone();
    let roaming = home.join("AppData").join("Roaming");
    let at = |path: &str| {
        path.split('/')
            .fold(home.clone(), |base, part| base.join(part))
    };
    let shared = (at(".agents/skills"), RootKind::Shared);
    let claude = (at(".claude/skills"), RootKind::Foreign);
    let own = |path: PathBuf| (path, RootKind::Own);
    let locations = preset_locations("windows", &roots);

    for (kind, strategy, expected) in [
        (
            "claudeCode",
            InstallStrategy::Own,
            vec![own(at(".claude/skills"))],
        ),
        (
            "codex",
            InstallStrategy::Shared,
            vec![
                own(at(".codex/skills")),
                shared.clone(),
                (at(".codex/skills/.system"), RootKind::System),
            ],
        ),
        (
            "opencode",
            InstallStrategy::Shared,
            vec![
                own(at(".config/opencode/skills")),
                claude.clone(),
                shared.clone(),
            ],
        ),
        (
            "cursor",
            InstallStrategy::Shared,
            vec![own(at(".cursor/skills")), shared.clone()],
        ),
        (
            "antigravity",
            InstallStrategy::Shared,
            vec![
                own(at(".gemini/config/skills")),
                own(at(".gemini/antigravity-cli/skills")),
                own(at(".gemini/skills")),
                shared.clone(),
            ],
        ),
        (
            "devin",
            InstallStrategy::Shared,
            vec![
                own(roaming.join("devin").join("skills")),
                own(roaming.join("cognition").join("skills")),
                shared.clone(),
            ],
        ),
        (
            "mimocode",
            InstallStrategy::Shared,
            vec![own(at(".config/mimocode/skills")), shared.clone()],
        ),
        (
            "dsh",
            InstallStrategy::Shared,
            vec![own(at(".dsh/skills")), shared.clone()],
        ),
        (
            "xiaomiMimo",
            InstallStrategy::Own,
            vec![(
                roaming
                    .join("Xiaomi MiMo")
                    .join("engine-config")
                    .join("skills"),
                RootKind::Builtin,
            )],
        ),
        (
            "alma",
            InstallStrategy::Own,
            vec![own(at(".config/alma/skills")), claude.clone()],
        ),
        (
            "qoder",
            InstallStrategy::Own,
            vec![own(at(".qoder/skills"))],
        ),
        (
            "qoderCn",
            InstallStrategy::Own,
            vec![own(at(".qoder-cn/skills"))],
        ),
        ("kiro", InstallStrategy::Own, vec![own(at(".kiro/skills"))]),
        (
            "trae",
            InstallStrategy::Own,
            vec![own(at(".trae/skills")), own(at(".trae-cn/skills"))],
        ),
    ] {
        let location = find(&locations, kind);
        assert_eq!(location.strategy, strategy, "{kind} 的安装方式");
        assert_eq!(reads(location), expected, "{kind} 的读取目录");
        assert!(
            location
                .read_roots
                .iter()
                .all(|root| !root.verified.is_empty()),
            "{kind} 的每个读取目录都要写明依据"
        );
    }
    for (kind, access) in [
        ("codex", Access::Writable),
        ("claudeCowork", Access::Special),
        ("cherryStudio", Access::Special),
        ("xiaomiMimo", Access::Builtin),
        ("orcaBots", Access::Isolated),
    ] {
        assert_eq!(find(&locations, kind).access, access, "{kind}");
    }
    // 切换工具自己的仓库不是 Harness。
    assert!(!locations
        .iter()
        .flat_map(|location| &location.read_roots)
        .any(|root| root.path.to_string_lossy().contains("cc-switch")));
}

#[test]
fn devin_only_warns_about_the_misplaced_folder_on_windows() {
    let roots = roots(None);
    let misplaced = roots.home.join(".config").join("devin").join("skills");
    let windows = preset_locations("windows", &roots);
    assert_eq!(find(&windows, "devin").misplaced, vec![misplaced.clone()]);
    let macos = preset_locations("macos", &roots);
    assert!(find(&macos, "devin").misplaced.is_empty());
    assert_eq!(find(&macos, "devin").skills_path, Some(misplaced));
}

#[test]
fn tool_specific_environment_variables_move_their_own_folders() {
    let codex = PathBuf::from("/synthetic-codex");
    let claude = PathBuf::from("/synthetic-claude");
    let dsh = PathBuf::from("/synthetic-dsh");
    let agents = PathBuf::from("/synthetic-agents");
    let base = roots(None);
    let home = base.home.clone();
    let moved = PlatformRoots {
        codex_home: Some(codex.clone()),
        claude_config_dir: Some(claude.clone()),
        dsh_home: Some(dsh.clone()),
        dsh_agents_home: Some(agents.clone()),
        ..base
    };
    for os in ["windows", "macos"] {
        let locations = preset_locations(os, &moved);
        let of = |kind: &str| find(&locations, kind);
        assert_eq!(of("codex").skills_path, Some(codex.join("skills")), "{os}");
        assert_eq!(
            of("codex").mcp_config_path,
            Some(codex.join("config.toml")),
            "{os}"
        );
        assert_eq!(
            reads(of("codex")).last().unwrap(),
            &(codex.join("skills").join(".system"), RootKind::System),
            "{os}"
        );
        assert_eq!(
            of("claudeCode").skills_path,
            Some(claude.join("skills")),
            "{os}"
        );
        assert_eq!(
            of("claudeCode").mcp_config_path,
            Some(claude.join(".claude.json")),
            "{os}"
        );
        assert_eq!(of("dsh").skills_path, Some(dsh.join("skills")), "{os}");
        // 改过的 agents 目录只有 dsh 自己读，不再是大家共用的那一个。
        assert_eq!(of("dsh").strategy, InstallStrategy::Own, "{os}");
        assert_eq!(
            reads(of("dsh")),
            vec![
                (dsh.join("skills"), RootKind::Own),
                (agents.join("skills"), RootKind::Foreign),
            ],
            "{os}"
        );
        // 其他工具仍读用户目录下的共享目录与 Claude 目录。
        assert!(reads(of("opencode"))
            .contains(&(home.join(".claude").join("skills"), RootKind::Foreign)));
    }
}

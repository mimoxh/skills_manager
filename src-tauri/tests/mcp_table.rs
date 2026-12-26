//! 声明式单表的公开行为：十九个内置 Harness 的 MCP 声明、可写目标、路径规则与目标名解析。
//! 期望值全部是手写字面量，不用被测代码重算。

use skill_sync_manager_lib::{
    harness::{PlatformRoots, PRESET_TYPES},
    legacy_migration::LegacyLocations,
    mcp_spec::{self, Level, McpDecl},
    models::AgentType,
};
use std::path::PathBuf;

fn roots() -> PlatformRoots {
    let home = PathBuf::from("/H");
    PlatformRoots {
        roaming_app_data: Some(home.join("AppData").join("Roaming")),
        local_app_data: Some(home.join("AppData").join("Local")),
        app_support: Some(home.join("Library").join("Application Support")),
        home,
        ..PlatformRoots::default()
    }
}

fn surfaces(agent_type: &AgentType) -> &'static [mcp_spec::Surface] {
    match mcp_spec::declared(agent_type) {
        Some(McpDecl::Files(surfaces)) => surfaces,
        _ => &[],
    }
}

fn state_of(agent_type: &AgentType) -> &'static str {
    match mcp_spec::declared(agent_type) {
        Some(McpDecl::Files(surfaces)) => {
            if surfaces.iter().any(|surface| surface.readonly.is_none()) {
                "writable"
            } else {
                "readonly"
            }
        }
        Some(McpDecl::Unverified { .. }) => "unverified",
        Some(McpDecl::Excluded(_)) => "excluded",
        None => "none",
    }
}

fn targets_of(agent_type: &AgentType) -> Vec<&'static str> {
    surfaces(agent_type)
        .iter()
        .map(|surface| surface.id)
        .collect()
}

#[test]
fn every_builtin_harness_declares_its_mcp_config() {
    // （类型，状态，目标名）全表手抄；顺序即 PRESET_TYPES 的顺序。
    let expected: [(&str, &str, &[&str]); 19] = [
        ("codex", "writable", &["codex"]),
        ("claude", "unverified", &[]),
        ("claudeCode", "writable", &["claudeCode"]),
        ("claudeCowork", "excluded", &[]),
        ("cursor", "writable", &["cursor"]),
        ("trae", "writable", &["trae"]),
        ("opencode", "writable", &["opencode"]),
        ("cherryStudio", "excluded", &[]),
        ("antigravity", "writable", &["antigravity"]),
        ("devin", "writable", &["devin"]),
        ("mimocode", "writable", &["mimocode"]),
        ("xiaomiMimo", "unverified", &[]),
        ("alma", "writable", &["alma"]),
        ("qoder", "writable", &["qoder.ide", "qoder.cli"]),
        ("qoderCn", "writable", &["qoderCn.ide", "qoderCn.cli"]),
        ("dsh", "readonly", &["dsh"]),
        ("orcaBots", "excluded", &[]),
        ("hermes", "readonly", &["hermes"]),
        ("kiro", "writable", &["kiro"]),
    ];
    assert_eq!(PRESET_TYPES.len(), expected.len(), "预设数量应与表一致");
    for ((kind, state, targets), agent_type) in expected.iter().zip(PRESET_TYPES.iter()) {
        assert_eq!(agent_type.as_str(), *kind, "PRESET_TYPES 顺序变了");
        assert_eq!(state_of(agent_type), *state, "{kind} 的状态");
        assert_eq!(&targets_of(agent_type), targets, "{kind} 的目标");
    }

    // 目标名不重复。
    let mut ids: Vec<&'static str> = PRESET_TYPES
        .iter()
        .flat_map(|agent_type| targets_of(agent_type))
        .collect();
    let total = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), total, "目标名有重复");

    // 任何两份配置在 Windows 与 macOS 都不共享文件。
    for os in ["windows", "macos"] {
        let roots = roots();
        let place = mcp_spec::Place { os, roots: &roots };
        let mut seen = std::collections::HashMap::new();
        for agent_type in PRESET_TYPES.iter() {
            for surface in surfaces(agent_type) {
                for file in (surface.files)(&place) {
                    let key = file.to_string_lossy().replace('\\', "/").to_lowercase();
                    if let Some(other) = seen.insert(key, surface.id) {
                        panic!("{os}：{} 与 {} 共享 {}", other, surface.id, file.display());
                    }
                }
            }
        }
    }
}

#[test]
fn only_reviewed_targets_are_writable() {
    let writable: Vec<&'static str> = PRESET_TYPES
        .iter()
        .flat_map(|agent_type| surfaces(agent_type))
        .filter(|surface| surface.readonly.is_none())
        .map(|surface| surface.id)
        .collect();
    assert_eq!(
        writable,
        [
            "codex",
            "claudeCode",
            "cursor",
            "trae",
            "opencode",
            "antigravity",
            "devin",
            "mimocode",
            "alma",
            "qoder.ide",
            "qoder.cli",
            "qoderCn.ide",
            "qoderCn.cli",
            "kiro",
        ]
    );
    for agent_type in PRESET_TYPES.iter() {
        for surface in surfaces(agent_type) {
            if surface.readonly.is_none() {
                assert_ne!(
                    surface.evidence.0,
                    Level::ThirdParty,
                    "{} 可写但只有第三方证据",
                    surface.id
                );
            }
        }
    }
}

fn files_on(os: &str, agent_type: &AgentType) -> Vec<Vec<String>> {
    let roots = roots();
    let place = mcp_spec::Place { os, roots: &roots };
    surfaces(agent_type)
        .iter()
        .map(|surface| {
            (surface.files)(&place)
                .iter()
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .collect()
        })
        .collect()
}

#[test]
fn each_config_file_is_where_the_tool_looks() {
    // 每个目标在 Windows 与 macOS 的完整文件列表，手抄自设计表。
    let cases: [(&str, &[&str], &[&str]); 16] = [
        (
            "codex",
            &["/H/.codex/config.toml"],
            &["/H/.codex/config.toml"],
        ),
        ("claudeCode", &["/H/.claude.json"], &["/H/.claude.json"]),
        ("cursor", &["/H/.cursor/mcp.json"], &["/H/.cursor/mcp.json"]),
        (
            "trae",
            &["/H/AppData/Roaming/Trae/User/mcp.json"],
            &["/H/Library/Application Support/Trae/User/mcp.json"],
        ),
        (
            "opencode",
            &[
                "/H/.config/opencode/opencode.json",
                "/H/.config/opencode/opencode.jsonc",
            ],
            &[
                "/H/.config/opencode/opencode.json",
                "/H/.config/opencode/opencode.jsonc",
            ],
        ),
        (
            "antigravity",
            &["/H/.gemini/config/mcp_config.json"],
            &["/H/.gemini/config/mcp_config.json"],
        ),
        (
            "devin",
            &["/H/AppData/Roaming/devin/mcp_config.json"],
            &["/H/.config/devin/mcp_config.json"],
        ),
        (
            "mimocode",
            &[
                "/H/.config/mimocode/config.json",
                "/H/.config/mimocode/mimocode.json",
                "/H/.config/mimocode/mimocode.jsonc",
            ],
            &[
                "/H/.config/mimocode/config.json",
                "/H/.config/mimocode/mimocode.json",
                "/H/.config/mimocode/mimocode.jsonc",
            ],
        ),
        (
            "alma",
            &["/H/.config/alma/mcp.json"],
            &["/H/.config/alma/mcp.json"],
        ),
        (
            "qoder.ide",
            &["/H/.qoder/mcp.json"],
            &["/H/.qoder/mcp.json"],
        ),
        (
            "qoder.cli",
            &["/H/.qoder/settings.json"],
            &["/H/.qoder/settings.json"],
        ),
        (
            "qoderCn.ide",
            &["/H/.qoder-cn/mcp.json"],
            &["/H/.qoder-cn/mcp.json"],
        ),
        (
            "qoderCn.cli",
            &["/H/.qoder-cn/settings.json"],
            &["/H/.qoder-cn/settings.json"],
        ),
        (
            "dsh",
            &["/H/.dsh/cordis.patch.yml"],
            &["/H/.dsh/cordis.patch.yml"],
        ),
        (
            "hermes",
            &[
                "/H/.hermes/config.yaml",
                "/H/AppData/Local/hermes/config.yaml",
            ],
            &["/H/.hermes/config.yaml"],
        ),
        (
            "kiro",
            &["/H/.kiro/settings/mcp.json"],
            &["/H/.kiro/settings/mcp.json"],
        ),
    ];
    for (target, windows, macos) in cases {
        let (agent_type, surface) =
            mcp_spec::find(target).unwrap_or_else(|| panic!("缺少目标 {target}"));
        let mut windows_files = files_on("windows", &agent_type);
        let mut macos_files = files_on("macos", &agent_type);
        if surface.label.is_empty() {
            assert_eq!(windows_files.len(), 1, "{target} 应只有一份配置");
        }
        let index = surfaces(&agent_type)
            .iter()
            .position(|candidate| candidate.id == target)
            .unwrap();
        assert_eq!(
            windows_files.remove(index),
            windows.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            "{target} windows"
        );
        assert_eq!(
            macos_files.remove(index),
            macos.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            "{target} macos"
        );
    }
    // 环境变量各搬各的目录。
    let base = roots();
    let moved = PlatformRoots {
        codex_home: Some(PathBuf::from("/C")),
        claude_config_dir: Some(PathBuf::from("/CC")),
        mimocode_home: Some(PathBuf::from("/M")),
        kiro_home: Some(PathBuf::from("/K")),
        hermes_home: Some(PathBuf::from("/HE")),
        qoder_config_dir: Some(PathBuf::from("/QC")),
        qodercn_config_dir: Some(PathBuf::from("/CN")),
        dsh_home: Some(PathBuf::from("/D")),
        xdg_config_home: Some(PathBuf::from("/X")),
        ..base
    };
    let place = mcp_spec::Place {
        os: "macos",
        roots: &moved,
    };
    let first = |target: &str| {
        let (_, surface) = mcp_spec::find(target).unwrap();
        (surface.files)(&place)
            .first()
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/")
    };
    assert_eq!(first("codex"), "/C/config.toml");
    assert_eq!(first("claudeCode"), "/CC/.claude.json");
    assert_eq!(first("mimocode"), "/M/config/config.json");
    assert_eq!(first("kiro"), "/K/settings/mcp.json");
    assert_eq!(first("hermes"), "/HE/config.yaml");
    assert_eq!(first("qoder.cli"), "/QC/settings.json");
    assert_eq!(first("qoderCn.cli"), "/CN/settings.json");
    assert_eq!(first("dsh"), "/D/cordis.patch.yml");
    assert_eq!(first("opencode"), "/X/opencode/opencode.json");
}

#[test]
fn a_harness_with_two_configs_needs_a_precise_target() {
    let loc = LegacyLocations {
        data_dir: PathBuf::from("/unused-data"),
        hub_dir: PathBuf::from("/unused-hub"),
    };
    // 写全就认，大小写不敏感但返回标准拼写。
    assert_eq!(
        mcp_spec::canonical_target(&loc, "qoder.ide").unwrap(),
        "qoder.ide"
    );
    assert_eq!(
        mcp_spec::canonical_target(&loc, "QODER.CLI").unwrap(),
        "qoder.cli"
    );
    assert_eq!(
        mcp_spec::canonical_target(&loc, "qoderCn.ide").unwrap(),
        "qoderCn.ide"
    );
    // 只有一份配置的按类型名就行。
    assert_eq!(mcp_spec::canonical_target(&loc, "codex").unwrap(), "codex");
    assert_eq!(
        mcp_spec::canonical_target(&loc, "claudeCode").unwrap(),
        "claudeCode"
    );
    // 有几份的必须写明。
    let error = mcp_spec::canonical_target(&loc, "qoder").unwrap_err();
    assert_eq!(
        error.to_string(),
        "Qoder 有几份 MCP 配置，请写明 qoder.ide 或 qoder.cli"
    );
    let error = mcp_spec::canonical_target(&loc, "qoderCn").unwrap_err();
    assert_eq!(
        error.to_string(),
        "Qoder CN 有几份 MCP 配置，请写明 qoderCn.ide 或 qoderCn.cli"
    );
    // 没有 MCP 配置的类型返回类型名，之后按声明的原因拦住。
    assert_eq!(
        mcp_spec::canonical_target(&loc, "claude").unwrap(),
        "claude"
    );
    assert_eq!(
        mcp_spec::canonical_target(&loc, "orcaBots").unwrap(),
        "orcaBots"
    );
}

#[test]
fn target_names_are_human_readable() {
    assert_eq!(mcp_spec::target_name("qoder.cli"), "Qoder CLI");
    assert_eq!(mcp_spec::target_name("qoder.ide"), "Qoder IDE");
    assert_eq!(mcp_spec::target_name("qoderCn.ide"), "Qoder CN IDE");
    assert_eq!(mcp_spec::target_name("codex"), "Codex");
    assert_eq!(mcp_spec::target_name("claudeCode"), "Claude Code");
}

/// 两份 README 的「MCP 配置一览」和单表一致：每一份配置的位置、写入目标名和能不能写。
#[test]
fn the_readmes_list_every_mcp_config() {
    let windows = PlatformRoots {
        home: "%USERPROFILE%".into(),
        roaming_app_data: Some("%APPDATA%".into()),
        local_app_data: Some("%LOCALAPPDATA%".into()),
        ..PlatformRoots::default()
    };
    let macos = PlatformRoots {
        home: "~".into(),
        app_support: Some("~/Library/Application Support".into()),
        ..PlatformRoots::default()
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    // 文件、表的标题、可写、只读、待核实、不支持
    for (file, title, states) in [
        (
            "README.md",
            "#### MCP 配置一览",
            ["可写", "只能导入", "待核实", "不支持"],
        ),
        (
            "README_EN.md",
            "#### MCP configuration files",
            ["Writable", "Import only", "Unverified", "Not supported"],
        ),
    ] {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        let table = text
            .split_once(title)
            .unwrap_or_else(|| panic!("{file} 缺少「{title}」"))
            .1;
        let table = table.split("\n#").next().unwrap();
        let row = |name: &str| {
            let name = match name {
                "小米 MiMo 桌面版" if file == "README_EN.md" => "Xiaomi MiMo desktop",
                name => name,
            };
            let start = format!("| {name} |");
            let mut rows = table.lines().filter(|line| line.starts_with(&start));
            let row = rows.next().unwrap_or_else(|| panic!("{file} 缺少 {name}"));
            assert!(rows.next().is_none(), "{file} 里 {name} 有两行");
            row.to_string()
        };
        for agent_type in PRESET_TYPES.iter() {
            let state = match mcp_spec::declared(agent_type) {
                Some(McpDecl::Files(_)) => "",
                Some(McpDecl::Unverified { .. }) => states[2],
                _ => states[3],
            };
            if !state.is_empty() {
                let row = row(agent_type.default_name().unwrap());
                assert!(row.contains(state), "{file}：{row}");
            }
            for surface in surfaces(agent_type) {
                let row = row(&mcp_spec::target_name(surface.id));
                let writable = surface.readonly.is_none();
                let state = if writable { states[0] } else { states[1] };
                assert!(row.contains(state), "{file}：{row}");
                assert_eq!(
                    row.contains(&format!("| `{}` |", surface.id)),
                    writable,
                    "{row}"
                );
                for (os, roots, from, to) in [
                    ("windows", &windows, '/', "\\"),
                    ("macos", &macos, '\\', "/"),
                ] {
                    for path in (surface.files)(&mcp_spec::Place { os, roots }) {
                        let path = path.to_string_lossy().replace(from, to);
                        let name = path.rsplit(to).next().unwrap();
                        let shown = row.contains(&format!("`{path}`"))
                            || row.contains(&format!("`{name}`"));
                        assert!(shown, "{file} 的 {} 没写 {path}：{row}", surface.id);
                    }
                }
            }
        }
    }
}

use crate::{
    error::{AppError, AppResult},
    models::{ConflictPolicy, RemoteInstallOptions},
    service::AppService,
};
use std::io::{self, BufRead, Write};

#[cfg(windows)]
pub fn attach_console_if_needed(cmd: Option<&str>) {
    // MCP 服务使用标准 I/O 管道通信，禁止附加到父控制台
    if cmd == Some("mcp") {
        return;
    }
    extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
        fn GetStdHandle(n_std_handle: u32) -> isize;
        fn SetStdHandle(n_std_handle: u32, h_handle: isize) -> i32;
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *const std::ffi::c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: isize,
        ) -> isize;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;

    const GENERIC_READ: u32 = 0x80000000;
    const GENERIC_WRITE: u32 = 0x40000000;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const OPEN_EXISTING: u32 = 3;
    const INVALID_HANDLE_VALUE: isize = -1;

    unsafe {
        let stdout_h = GetStdHandle(STD_OUTPUT_HANDLE);
        // 如果当前没有标准输出句柄（GUI 子系统默认行为），尝试附加到父控制台并重定向
        if stdout_h == 0 || stdout_h == INVALID_HANDLE_VALUE {
            if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
                let conout_name: Vec<u16> = "CONOUT$\0".encode_utf16().collect();
                let conin_name: Vec<u16> = "CONIN$\0".encode_utf16().collect();

                let conout = CreateFileW(
                    conout_name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    0,
                );
                if conout != INVALID_HANDLE_VALUE {
                    SetStdHandle(STD_OUTPUT_HANDLE, conout);
                    SetStdHandle(STD_ERROR_HANDLE, conout);
                }

                let conin = CreateFileW(
                    conin_name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    0,
                );
                if conin != INVALID_HANDLE_VALUE {
                    SetStdHandle(STD_INPUT_HANDLE, conin);
                }
            }
        }
    }
}

#[cfg(not(windows))]
pub fn attach_console_if_needed(_cmd: Option<&str>) {}

pub fn run(service: AppService, args: &[String]) -> AppResult<()> {
    let first_arg = args.first().map(|s| s.as_str());
    attach_console_if_needed(first_arg);

    if args.is_empty() || args[0] == "--help" || args[0] == "-h" || args[0] == "help" {
        print_help();
        return Ok(());
    }

    let cmd = args[0].as_str();
    let rest = &args[1..];

    match cmd {
        "mcp" => {
            crate::mcp_server::run_stdio(service)?;
        }
        "list-agents" | "agents" => {
            let agents = service.list_agents()?;
            if rest.iter().any(|arg| arg == "--json") {
                let list: Vec<_> = agents.iter().map(crate::harness::agent_summary).collect();
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                println!("已配置的 Agent 列表 (共 {} 个):", agents.len());
                println!("{:<15} {:<25} {:<10} {:<30}", "ID", "名称", "中枢状态", "Skills 路径");
                println!("{}", "-".repeat(80));
                for a in agents {
                    let is_hub = a.agent_type == crate::models::AgentType::Universal
                        || crate::util::is_universal_skills_path(&a.skills_path);
                    let hub_str = if is_hub { "Universal 中枢" } else { "常规" };
                    println!("{:<15} {:<25} {:<10} {:<30}", a.id, a.name, hub_str, a.skills_path);
                }
            }
        }
        "add-agent" | "add-harness" => {
            let Some(type_name) = rest.first() else {
                return Err(AppError::Message(
                    "用法: skills-manager add-agent <type> [--name <名称>] [--path <技能目录>]".into(),
                ));
            };
            let is_custom = type_name == &crate::models::AgentType::Custom.as_str();
            let Some(agent_type) = (if is_custom {
                Some(crate::models::AgentType::Custom)
            } else {
                crate::harness::PRESET_TYPES
                    .iter()
                    .find(|agent_type| agent_type.as_str() == type_name)
                    .cloned()
            }) else {
                return Err(AppError::Message(format!(
                    "仅支持预设 Harness 类型或 custom：{}",
                    crate::harness::PRESET_TYPES
                        .iter()
                        .map(|agent_type| agent_type.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            };
            let mut name = None;
            let mut path = None;
            let mut mcp_config = None;
            let mut mcp_format = None;
            let mut json_output = false;
            let mut idx = 1;
            while idx < rest.len() {
                match rest[idx].as_str() {
                    "--name" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--name 需要提供名称".into()));
                        }
                        name = Some(rest[idx].clone());
                    }
                    "--path" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--path 需要提供技能目录".into()));
                        }
                        path = Some(rest[idx].clone());
                    }
                    "--mcp-config" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--mcp-config 需要提供配置文件".into()));
                        }
                        mcp_config = Some(rest[idx].clone());
                    }
                    "--mcp-format" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--mcp-format 需要提供格式".into()));
                        }
                        mcp_format = Some(rest[idx].clone());
                    }
                    "--json" => json_output = true,
                    other => {
                        return Err(AppError::Message(format!("未知参数: {other}")));
                    }
                }
                idx += 1;
            }
            if !is_custom && (name.is_some() || mcp_config.is_some() || mcp_format.is_some()) {
                return Err(AppError::Message(
                    "仅自定义 Harness 支持 --name、--mcp-config 与 --mcp-format".into(),
                ));
            }
            let adapter_config = if mcp_config.is_some() || mcp_format.is_some() {
                let mut config = serde_json::Map::new();
                if let Some(value) = mcp_config {
                    config.insert("mcpConfigPath".into(), value.into());
                }
                if let Some(value) = mcp_format {
                    config.insert("mcpFormat".into(), value.into());
                }
                Some(serde_json::Value::Object(config))
            } else {
                None
            };
            let saved = service.add_agent(crate::models::AgentProfile {
                id: String::new(),
                name: name.unwrap_or_default(),
                agent_type,
                skills_path: path.unwrap_or_default(),
                adapter_config,
                user_tags: Vec::new(),
                supports_universal: false,
            })?;
            if json_output {
                println!("{}", serde_json::to_string_pretty(&crate::harness::agent_summary(&saved))?);
            } else {
                println!("已添加 {}（{}）", saved.name, saved.id);
            }
        }
        "edit-agent" | "edit-harness" => {
            let Some(agent_id) = rest.first() else {
                return Err(AppError::Message(
                    "用法: skills-manager edit-agent <id> [--name <名称>] [--path <目录>] [--mcp-config <文件> --mcp-format <格式>] [--no-mcp] [--json]".into(),
                ));
            };
            let mut name = None;
            let mut path = None;
            let mut mcp_config = None;
            let mut mcp_format = None;
            let mut no_mcp = false;
            let mut json_output = false;
            let mut idx = 1;
            while idx < rest.len() {
                match rest[idx].as_str() {
                    "--name" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--name 需要提供名称".into()));
                        }
                        name = Some(rest[idx].clone());
                    }
                    "--path" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--path 需要提供技能目录".into()));
                        }
                        path = Some(rest[idx].clone());
                    }
                    "--mcp-config" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--mcp-config 需要提供配置文件".into()));
                        }
                        mcp_config = Some(rest[idx].clone());
                    }
                    "--mcp-format" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--mcp-format 需要提供格式".into()));
                        }
                        mcp_format = Some(rest[idx].clone());
                    }
                    "--no-mcp" => no_mcp = true,
                    "--json" => json_output = true,
                    other => return Err(AppError::Message(format!("未知参数: {other}"))),
                }
                idx += 1;
            }
            if no_mcp && (mcp_config.is_some() || mcp_format.is_some()) {
                return Err(AppError::Message("--no-mcp 不能同时指定 MCP 配置".into()));
            }
            let mut profile = service
                .list_agents()?
                .into_iter()
                .find(|agent| &agent.id == agent_id)
                .ok_or_else(|| AppError::Message(format!("找不到 Agent: {}", agent_id)))?;
            if profile.agent_type != crate::models::AgentType::Custom {
                return Err(AppError::Message("只能编辑自定义 Harness".into()));
            }
            if let Some(value) = name {
                profile.name = value;
            }
            if let Some(value) = path {
                profile.skills_path = value;
            }
            if no_mcp {
                profile.adapter_config = None;
            } else if mcp_config.is_some() || mcp_format.is_some() {
                let mut config = profile
                    .adapter_config
                    .take()
                    .and_then(|value| value.as_object().cloned())
                    .unwrap_or_default();
                if let Some(value) = mcp_config {
                    config.insert("mcpConfigPath".into(), value.into());
                }
                if let Some(value) = mcp_format {
                    config.insert("mcpFormat".into(), value.into());
                }
                profile.adapter_config = Some(serde_json::Value::Object(config));
            }
            let saved = service.add_agent(profile)?;
            if json_output {
                println!("{}", serde_json::to_string_pretty(&crate::harness::agent_summary(&saved))?);
            } else {
                println!("已保存 {}（{}）", saved.name, saved.id);
            }
        }
        "remove-agent" | "remove-harness" => {
            let Some(agent_id) = rest.first() else {
                return Err(AppError::Message(
                    "用法: skills-manager remove-agent <id> [--yes]".into(),
                ));
            };
            let mut confirmed = false;
            for arg in &rest[1..] {
                match arg.as_str() {
                    "--yes" | "-y" => confirmed = true,
                    other => return Err(AppError::Message(format!("未知参数: {other}"))),
                }
            }
            let agent = service
                .list_agents()?
                .into_iter()
                .find(|agent| &agent.id == agent_id)
                .ok_or_else(|| AppError::Message(format!("找不到 Agent: {}", agent_id)))?;
            if agent.agent_type != crate::models::AgentType::Custom {
                return Err(AppError::Message("只能删除自定义 Harness".into()));
            }
            let installed = service.harness_installed_skills(agent_id)?;
            if !confirmed && !installed.is_empty() {
                return Err(AppError::Message(format!(
                    "{} 已有 {} 个安装：{}；删除 Harness 设置不会删除 {} 中的文件。确认删除请加 --yes",
                    agent.name,
                    installed.len(),
                    installed.join("、"),
                    agent.skills_path
                )));
            }
            service.remove_agent(agent_id)?;
            println!(
                "已删除 Harness 设置 {}；目录 {} 中的文件未删除",
                agent.name, agent.skills_path
            );
        }
        "harness-presets" | "presets" => {
            let presets = service.list_harness_presets()?;
            if rest.iter().any(|arg| arg == "--json") {
                println!("{}", serde_json::to_string_pretty(&presets)?);
            } else {
                let main: Vec<_> = presets.iter().filter(|preset| preset.in_main_list).collect();
                let menu: Vec<_> = presets.iter().filter(|preset| !preset.in_main_list).collect();
                println!("主列表中的预设 Harness ({} 个):", main.len());
                for preset in &main {
                    println!("- {} [{}]", preset.name, serde_json::to_string(&preset.status)?.trim_matches('"'));
                    println!("  技能目录: {}", preset.skills_path.as_deref().unwrap_or("无"));
                    println!("  MCP 配置: {}", preset.mcp_config_path.as_deref().unwrap_or("无"));
                    if let Some(message) = &preset.message {
                        println!("  异常: {}", message);
                    }
                }
                println!("「添加」菜单中的预设 Harness（未检测到，可用 add-agent 手动添加，{} 个）:", menu.len());
                for preset in &menu {
                    println!("- {} [{}]", preset.name, serde_json::to_string(&preset.status)?.trim_matches('"'));
                    println!("  默认技能目录: {}", preset.skills_path.as_deref().unwrap_or("无"));
                }
            }
        }
        "list-skills" | "skills" => {
            let skills = service.scan_agent_skills()?;
            println!("已安装的 Skills 列表 (共 {} 个):", skills.len());
            println!("{:<25} {:<10} {:<20} {:<25}", "标题", "版本", "中枢托管", "已安装 Agent");
            println!("{}", "-".repeat(80));
            for s in skills {
                let ver = s.best_copy.version.unwrap_or_else(|| "1.0.0".to_string());
                let hub_str = if s.is_universal { "是" } else { "否" };
                let agents_str = s.installed_agent_ids.join(", ");
                println!("{:<25} {:<10} {:<20} {:<25}", s.title, ver, hub_str, agents_str);
            }
        }
        "inspect" => {
            if rest.is_empty() {
                return Err(AppError::Message("用法: skills-manager inspect <github-url 或本地路径>".into()));
            }
            let url = &rest[0];
            println!("正在探测来源: {}", url);
            let insp = service.inspect_remote_source(url)?;
            println!("仓库名称: {}", insp.repo_name);
            println!("检测类型: {:?}", insp.detected_type);
            if !insp.skills.is_empty() {
                println!("\n包含 Skills ({} 个):", insp.skills.len());
                for s in &insp.skills {
                    println!("  - {} (版本: {})", s.title, s.version.as_deref().unwrap_or("1.0.0"));
                    if !s.description.is_empty() {
                        println!("    简介: {}", s.description);
                    }
                }
            }
            if !insp.mcp_servers.is_empty() {
                println!("\n包含 MCP 服务 ({} 个):", insp.mcp_servers.len());
                for m in &insp.mcp_servers {
                    println!("  - {} (命令: {:?} {:?})", m.name, m.command, m.args);
                }
            }
        }
        "install" => {
            if rest.is_empty() {
                return Err(AppError::Message("用法: skills-manager install <source> [--target <agent_id...>]".into()));
            }
            let source = &rest[0];
            let mut target_agents = Vec::new();
            let mut conflict_policy = ConflictPolicy::BackupOverwrite;
            let mut non_interactive = false;

            let mut idx = 1;
            while idx < rest.len() {
                match rest[idx].as_str() {
                    "--target" | "-t" => {
                        idx += 1;
                        while idx < rest.len() && !rest[idx].starts_with('-') {
                            target_agents.push(rest[idx].clone());
                            idx += 1;
                        }
                        continue;
                    }
                    "--to-hub" => {}
                    "--no-hub" => {
                        return Err(AppError::Message("已取消仅本机安装；Skill 必须保存到中枢。".into()));
                    }
                    "--conflict" => {
                        idx += 1;
                        if idx < rest.len() {
                            conflict_policy = match rest[idx].as_str() {
                                "skip" => ConflictPolicy::Skip,
                                "rename" => ConflictPolicy::Rename,
                                _ => ConflictPolicy::BackupOverwrite,
                            };
                        }
                    }
                    "--non-interactive" | "-y" => {
                        non_interactive = true;
                    }
                    _ => {}
                }
                idx += 1;
            }

            // 如果未指定 target_agent_ids，进行终端提问或探测
            if target_agents.is_empty() {
                let inspection = service.inspect_remote_source(source)?;
                println!("已识别到来自 '{}' 的技能:", source);
                for s in &inspection.skills {
                    println!("  - {} (v{})", s.title, s.version.as_deref().unwrap_or("1.0.0"));
                }

                if non_interactive {
                    println!("未指定目标 Agent：仅保存到中枢。补充 --target 可创建 Agent 链接。");
                } else {
                    println!("\n请选择要安装到的 Agent 目录：");
                    for (i, a) in inspection.available_agents.iter().enumerate() {
                        let hint = if a.is_hub { " [推荐: Universal 中枢]" } else { "" };
                        println!("  [{}] {} ({}){}", i + 1, a.name, a.id, hint);
                    }
                    print!("输入序号 (多个以逗号分隔，直接回车仅保存到中枢): ");
                    io::stdout().flush().ok();

                    let mut input = String::new();
                    let stdin = io::stdin();
                    stdin.lock().read_line(&mut input).ok();
                    let input_trimmed = input.trim();

                    if !input_trimmed.is_empty() {
                        for part in input_trimmed.split(',') {
                            if let Ok(num) = part.trim().parse::<usize>() {
                                if num >= 1 && num <= inspection.available_agents.len() {
                                    target_agents.push(inspection.available_agents[num - 1].id.clone());
                                }
                            } else {
                                // 允许直接输入 agent id
                                target_agents.push(part.trim().to_string());
                            }
                        }
                    }
                }
            }

            println!("正在安装到: {:?} ...", target_agents);
            let res = service.install_remote_source(RemoteInstallOptions {
                url: source.to_string(),
                target_agent_ids: target_agents,
                conflict_policy,
                to_hub: Some(true),
                selected_skills: vec![],
            })?;

            println!("✓ {}", res.message);
            for r in res.results {
                let method = r
                    .distribution_method
                    .as_deref()
                    .map(|value| format!(" / {value}"))
                    .unwrap_or_default();
                println!("  [{}{}] {} -> {}", r.action, method, r.skill_id, r.target_path);
                println!("    {}", r.message);
            }
        }
        "verify-harness" | "verify" => {
            let Some(agent_id) = rest.first() else {
                return Err(AppError::Message(
                    "用法: skills-manager verify-harness <id> [--skill <技能标题>] [--result passed|failed] [--note <文本>] [--json]".into(),
                ));
            };
            let mut skill = None;
            let mut result = None;
            let mut note = None;
            let mut json_output = false;
            let mut idx = 1;
            while idx < rest.len() {
                match rest[idx].as_str() {
                    "--skill" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--skill 需要提供技能标题".into()));
                        }
                        skill = Some(rest[idx].clone());
                    }
                    "--result" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--result 需要提供 passed 或 failed".into()));
                        }
                        result = Some(rest[idx].clone());
                    }
                    "--note" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--note 需要提供文本".into()));
                        }
                        note = Some(rest[idx].clone());
                    }
                    "--json" => json_output = true,
                    other => return Err(AppError::Message(format!("未知参数: {other}"))),
                }
                idx += 1;
            }
            let verification = if let Some(result) = result {
                service.record_harness_verification(
                    agent_id,
                    skill.as_deref(),
                    &result,
                    note,
                )?
            } else {
                service.harness_verification(agent_id, skill.as_deref())?
            };
            if json_output {
                println!("{}", serde_json::to_string_pretty(&verification)?);
            } else {
                println!("人工验收步骤（{}）:", verification.harness_name);
                for (index, step) in verification.steps.iter().enumerate() {
                    println!("{}. {}", index + 1, step);
                }
                if verification.records.is_empty() {
                    println!("暂无验收记录。");
                } else {
                    println!("验收记录（最新在前）:");
                    for record in &verification.records {
                        println!(
                            "- {} [{}] {}{}",
                            record.recorded_at,
                            record.result,
                            record.skill.as_deref().unwrap_or("全部技能"),
                            record.note.as_deref().map(|note| format!("：{note}")).unwrap_or_default()
                        );
                    }
                }
            }
        }
        "uninstall" => {
            if rest.is_empty() {
                return Err(AppError::Message(
                    "用法: skills-manager uninstall <skill_id> [--target <agent_id...>] [--all]".into(),
                ));
            }
            let skill_id = &rest[0];
            let mut explicit_targets = Vec::new();
            let mut include_hub = false;
            let mut idx = 1;
            while idx < rest.len() {
                match rest[idx].as_str() {
                    "--target" | "-t" => {
                        idx += 1;
                        while idx < rest.len() && !rest[idx].starts_with('-') {
                            explicit_targets.push(rest[idx].clone());
                            idx += 1;
                        }
                        continue;
                    }
                    "--all" => {
                        include_hub = true;
                    }
                    _ => {}
                }
                idx += 1;
            }

            let skills = service.scan_agent_skills()?;
            let target_norm = crate::util::normalize_title(skill_id);
            let matching = skills
                .into_iter()
                .find(|s| crate::util::normalize_title(&s.title) == target_norm);
            if let Some(s) = matching {
                let targets = if !explicit_targets.is_empty() {
                    explicit_targets
                } else if include_hub {
                    s.installed_agent_ids.clone()
                } else {
                    let non_hub: Vec<String> = s
                        .installed_agent_ids
                        .iter()
                        .filter(|id| !id.starts_with("universal:"))
                        .cloned()
                        .collect();
                    if non_hub.is_empty() {
                        s.installed_agent_ids.clone()
                    } else {
                        non_hub
                    }
                };
                service.uninstall_skill_from_agents(&s.title, &targets)?;
                println!(
                    "✓ 已从 {} 个 Agent 中卸载技能 '{}'{}",
                    targets.len(),
                    s.title,
                    if targets.len() < s.installed_agent_ids.len() {
                        "（中枢原件已保留，使用 --all 可一并移除）"
                    } else {
                        ""
                    }
                );
            } else {
                println!("未找到技能 '{}'，可能未安装或已卸载。", skill_id);
            }
        }
        "sync" => {
            println!("正在触发多设备云同步...");
            let status = service.sync_now()?;
            println!("✓ 同步执行完成: 设备 ID: {}", status.device_id);
            if status.pending_conflicts > 0 {
                println!("! 存在 {} 个待处理的同步冲突，请在桌面端查看并解决。", status.pending_conflicts);
            }
        }
        _ => {
            eprintln!("未知指令: '{}'", cmd);
            print_help();
            return Err(AppError::Message(format!("未知指令: {}", cmd)));
        }
    }

    Ok(())
}

fn print_help() {
    println!("Skills Manager CLI & MCP - 集中管理与同步 Agent Skills 和 MCP 服务\n");
    println!("用法:");
    println!("  skills-manager                  启动桌面 GUI 界面");
    println!("  skills-manager mcp              以 MCP Server 模式运行 (stdio 协议，供 Agent 调用)");
    println!("  skills-manager list-agents      列出所有受管理的 Agent 与中枢目录（支持 --json）");
    println!("  skills-manager harness-presets  列出预设 Harness 的主列表与添加菜单（别名 presets，支持 --json）");
    println!("  skills-manager add-agent <type> 添加预设或 custom Harness（别名 add-harness，可用 --name/--path/--mcp-config/--mcp-format）");
    println!("  skills-manager edit-agent <id>  编辑自定义 Harness（别名 edit-harness，支持 --no-mcp/--json）");
    println!("  skills-manager remove-agent <id> 删除自定义 Harness 设置（别名 remove-harness，确认加 --yes）");
    println!("  skills-manager verify-harness <id> 显示或记录自定义 Harness 人工验收（别名 verify，支持 --json）");
    println!("  skills-manager list-skills      列出所有已安装技能及状态");
    println!("  skills-manager inspect <source> 探测 GitHub 仓库或本地目录中的 Skills/MCP");
    println!("  skills-manager install <source> 安装技能（默认交互式提问目标目录，支持 GitHub URL）");
    println!("    --target <id...>              指定目标 Agent ID（先用 list-agents 查询）");
    println!("    --to-hub                      兼容旧用法；Skill 始终先保存到中枢");
    println!("    --conflict <overwrite|skip|rename> 冲突策略");
    println!("    --non-interactive, -y         非交互模式");
    println!("  skills-manager uninstall <name> 从 Agent 中卸载指定技能");
    println!("  skills-manager sync             立即触发多设备技能云同步");
    println!("  skills-manager migration-preview 备份旧版数据并显示迁移预览（不做任何改动）");
    println!("    --json                        以 JSON 输出预览");
}

/// 迁移预览：备份旧版数据并输出预览，绝不构造 AppService、不改动任何 Harness。
pub fn migration_preview(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("migration-preview"));
    let json = args.iter().any(|a| a == "--json");
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let preview = crate::legacy_migration::prepare_preview(&locations)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&preview)?);
        return Ok(());
    }
    if preview.backup.reused {
        println!("沿用已有完整备份：{}（旧版数据未变化）", preview.backup.path);
    } else {
        println!("已备份旧版数据：{}", preview.backup.path);
    }
    println!("迁移预览（尚未做任何改动；预览阶段不上传任何内容、不改动任何 Harness）：");
    println!("技能映射：");
    if preview.skills.is_empty() {
        println!("  （无）");
    }
    for s in &preview.skills {
        let merged = if s.merged_with.is_empty() {
            String::new()
        } else {
            format!("（与 {} 内容相同，合并为同一修订）", s.merged_with.join("、"))
        };
        println!(
            "  {} → Skill {} / 变体 通用 / 版本 {} / 修订 {}{}",
            s.legacy_dir,
            s.skill,
            s.version,
            s.revision.chars().take(19).collect::<String>(),
            merged
        );
    }
    println!("分类映射（锁定）：");
    if preview.categories.is_empty() {
        println!("  （无）");
    }
    for c in &preview.categories {
        println!("  {}：{} → 分类 {}（锁定）", c.legacy_skill, c.legacy_tag, c.category);
    }
    println!("本机 Harness 标签（保留在本机，不关联分类）：");
    if preview.harness_tags.is_empty() {
        println!("  （无）");
    }
    for h in &preview.harness_tags {
        println!("  {}：{}", h.harness, h.tags.join(", "));
    }
    println!("无法识别的项（原样保留在备份中）：");
    if preview.unrecognized.is_empty() {
        println!("  （无）");
    }
    for u in &preview.unrecognized {
        println!("  {}（{}）：{}", u.item, u.path, u.reason);
    }
    println!("未确认迁移：旧版数据、旧中枢与 Harness 均未改动。确认迁移由后续版本提供。");
    Ok(())
}

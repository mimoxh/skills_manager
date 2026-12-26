use crate::{
    error::{AppError, AppResult},
    external_view,
    service::AppService,
};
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

/// 会改动资源库、Harness 或本机设置的命令：都要先预览、再回传确认码。
const GATED_COMMANDS: &[&str] = &[
    "add-agent",
    "add-harness",
    "add-library-mcp",
    "draft-promote",
    "edit-agent",
    "edit-harness",
    "harness-category-link",
    "harness-category-unlink",
    "harness-takeover",
    "hide-agent",
    "hide-harness",
    "import-mcp",
    "install",
    "library-add",
    "library-ai-approve",
    "library-ai-classify",
    "library-ai-config",
    "library-ai-dismiss",
    "library-category-add",
    "library-category-delete",
    "library-category-rename",
    "library-category-set",
    "library-category-unlock",
    "library-delete",
    "library-device-retire",
    "library-distribute",
    "library-import",
    "library-install",
    "library-install-keep",
    "library-install-unkeep",
    "library-link-distribute",
    "library-local-keep",
    "library-mcp-distribute",
    "library-mcp-fill",
    "library-mcp-restore",
    "library-pin",
    "library-purge",
    "library-recommend",
    "library-revision-restore",
    "library-rollback",
    "library-state-restore",
    "library-sync-config",
    "library-sync-decide",
    "library-sync-resolve",
    "library-takeover-register",
    "library-trash-restore",
    "library-unpin",
    "library-update",
    "library-upstream-check",
    "maintenance-skills-distribute",
    "library-verify",
    "migration-confirm",
    "migration-rollback",
    "remove-library-mcp",
    "stale-records-clean",
    "unhide-agent",
    "unhide-harness",
    "uninstall",
    "verify",
    "verify-harness",
];

/// 命令行 JSON 结果的唯一出口：外部 Agent 也会调用命令行，MCP 启动参数默认遮盖。
pub(crate) fn print_json(value: &impl serde::Serialize) -> AppResult<()> {
    let text = serde_json::to_string_pretty(value)?;
    println!("{}", external_view::json_text(&text).unwrap_or(text));
    Ok(())
}

/// 命令行报错的唯一出口：不带出配置里的内容。
pub fn print_error(error: &AppError) {
    let text = external_view::error_text(&error.to_string());
    eprintln!("[skills-manager] 错误: {text}");
}

static CONFIRM_CODE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// 取出写命令的 `--confirm-code <码>`；其余参数原样返回。
/// 缺少值或重复出现时不取，由命令自己的参数检查拒绝。
pub fn take_confirm_code(mut args: Vec<String>) -> Vec<String> {
    const FLAG: &str = "--confirm-code";
    let gated = args
        .first()
        .is_some_and(|command| GATED_COMMANDS.contains(&command.as_str()));
    let places: Vec<usize> = (0..args.len()).filter(|index| args[*index] == FLAG).collect();
    if let (true, [index]) = (gated, places.as_slice()) {
        if index + 1 < args.len() {
            let _ = CONFIRM_CODE.set(args.remove(index + 1));
            args.remove(*index);
        }
    }
    args
}

/// 写命令的唯一出口：没有确认码时只打印预览并返回 `None`，有确认码时核对后执行一次。
/// `show` 在文本模式下打印这个命令原有的预览。
pub(crate) fn submit_with<T: crate::change_gate::ChangeOp>(
    ctx: &crate::change_gate::Ctx,
    op: &T,
    json: bool,
    show: impl FnOnce() -> AppResult<()>,
) -> AppResult<Option<T::Out>> {
    use crate::change_gate::{submit, Entry, Outcome};
    let code = CONFIRM_CODE.get().map(String::as_str);
    match submit(ctx, &Entry::Cli, op, code)? {
        Outcome::Done(out) => Ok(Some(out)),
        Outcome::Pending(value) => {
            if json {
                print_json(&value)?;
            } else {
                show()?;
                print_pending(&value);
            }
            Ok(None)
        }
    }
}

pub(crate) fn submit<T: crate::change_gate::ChangeOp>(
    loc: &crate::legacy_migration::LegacyLocations,
    op: &T,
    json: bool,
) -> AppResult<Option<T::Out>> {
    submit_with(&crate::change_gate::Ctx::new(loc, None), op, json, || Ok(()))
}

fn print_pending(value: &serde_json::Value) {
    let text =
        |value: &serde_json::Value| external_view::error_text(value.as_str().unwrap_or_default());
    if value["title"].is_string() {
        println!("预览（未执行）：{}", text(&value["title"]));
        for change in value["preview"]["changes"].as_array().into_iter().flatten() {
            let kind = match change["change"].as_str() {
                Some("added") => "新增",
                Some("removed") => "删除",
                _ => "修改",
            };
            println!("  [{kind}] {}", text(&change["path"]));
        }
    }
    if value["blocked"].is_string() {
        println!("还不能执行：{}", text(&value["blocked"]));
    }
    for reason in value["approval"]["reasons"].as_array().into_iter().flatten() {
        println!("需要本人批准：{}", text(reason));
    }
    for part in ["approval", "confirmation"] {
        if value[part]["next"].is_string() {
            println!("{}", text(&value[part]["next"]));
        }
    }
    if value["confirmation"]["expiresAt"].is_string() {
        println!(
            "确认码只能用一次，{} 前有效；内容或参数变化后需要重新预览",
            text(&value["confirmation"]["expiresAt"])
        );
    }
}

/// 只读列出需要本人在桌面批准的申请；CLI 不能批准。
pub fn change_requests(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("change-requests"));
    let json = args.iter().any(|arg| arg == "--json");
    if let Some(other) = args.iter().find(|arg| *arg != "--json") {
        return Err(AppError::Message(format!("未知参数：{other}")));
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let list = crate::change_gate::list_requests(&locations, false)?;
    if json {
        print_json(&list)?;
        return Ok(());
    }
    let requests = list["requests"].as_array().cloned().unwrap_or_default();
    println!("批准申请（共 {} 个）：", requests.len());
    for request in &requests {
        println!(
            "  {} [{}] {}",
            request["id"].as_str().unwrap_or(""),
            crate::change_gate::status_text(request["status"].as_str().unwrap_or("")),
            request["title"].as_str().unwrap_or("")
        );
    }
    println!("批准或拒绝请在桌面工作台的「待批准」里进行。");
    Ok(())
}

/// 只读查看一个申请的预览、原因与结果。
pub fn change_request(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("change-request"));
    let (id, json) = single_name_arg(
        args,
        "用法: skills-manager change-request <申请编号> [--json]",
    )?;
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let request = crate::change_gate::get_request(&locations, &id)?;
    if json {
        print_json(&request)?;
        return Ok(());
    }
    println!(
        "{} [{}] {}",
        id,
        crate::change_gate::status_text(request["status"].as_str().unwrap_or("")),
        request["title"].as_str().unwrap_or("")
    );
    for reason in request["reasons"].as_array().into_iter().flatten() {
        println!("  原因：{}", reason.as_str().unwrap_or(""));
    }
    if let Some(error) = request["error"].as_str() {
        println!("  结果：{}", external_view::error_text(error));
    }
    Ok(())
}

/// 旧命令的 `--target a b c`：取到下一个参数为止，返回接着解析的位置。
fn take_targets(rest: &[String], at: usize, targets: &mut Vec<String>) -> AppResult<usize> {
    let values = rest[at + 1..]
        .iter()
        .take_while(|value| !value.starts_with('-'));
    let before = targets.len();
    targets.extend(values.cloned());
    if targets.len() == before {
        return Err(AppError::Message("缺少 --target 的值".into()));
    }
    Ok(at + 1 + targets.len() - before)
}

/// 旧命令转成的分发：有失败项时以非零退出，不当作成功。
fn run_legacy_distribution(
    ctx: &crate::change_gate::Ctx,
    op: &crate::maintenance::Distribute,
    json: bool,
) -> AppResult<()> {
    let show = || {
        print_distribution_preview(&op.preview(ctx)?);
        Ok(())
    };
    let Some(done) = submit_with(ctx, op, json, show)? else {
        return Ok(());
    };
    if json {
        print_json(&done)?;
    } else {
        print_distribution_preview(&done);
    }
    match &done.summary {
        Some(summary) if summary.failed > 0 => Err(AppError::Message(format!(
            "有 {} 项没有完成，原因见上面的结果",
            summary.failed
        ))),
        _ => Ok(()),
    }
}

pub fn run(service: AppService, args: &[String]) -> AppResult<()> {
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let ctx = crate::change_gate::Ctx::new(&locations, Some(&service));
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
            let include_hidden = rest.iter().any(|arg| arg == "--include-hidden");
            if rest.iter().any(|arg| arg == "--json") {
                print_json(&service.agent_summaries(include_hidden)?)?;
            } else {
                let agents = service.list_agents_with(include_hidden)?;
                let hidden = service.hidden_agent_ids()?;
                println!("已配置的 Agent 列表 (共 {} 个):", agents.len());
                println!("{:<15} {:<25} {:<10} {:<30}", "ID", "名称", "中枢状态", "Skills 路径");
                println!("{}", "-".repeat(80));
                for a in agents {
                    let is_hub = a.agent_type == crate::models::AgentType::Universal
                        || crate::util::is_universal_skills_path(&a.skills_path);
                    let hub_str = if is_hub {
                        "Universal 中枢"
                    } else if hidden.contains(&a.id) {
                        "已隐藏"
                    } else {
                        "常规"
                    };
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
            let op = crate::maintenance::HarnessSave {
                profile: crate::models::AgentProfile {
                    id: String::new(),
                    name: name.unwrap_or_default(),
                    agent_type,
                    skills_path: path.unwrap_or_default(),
                    adapter_config,
                    user_tags: Vec::new(),
                    supports_universal: false,
                },
            };
            let Some(saved) = submit_with(&ctx, &op, json_output, || Ok(()))? else {
                return Ok(());
            };
            if json_output {
                print_json(&saved)?;
            } else {
                println!(
                    "已添加 {}（{}）",
                    saved["name"].as_str().unwrap_or(""),
                    saved["id"].as_str().unwrap_or("")
                );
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
            let mut profile = service.agent_by_id(agent_id)?;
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
            let op = crate::maintenance::HarnessSave { profile };
            let Some(saved) = submit_with(&ctx, &op, json_output, || Ok(()))? else {
                return Ok(());
            };
            if json_output {
                print_json(&saved)?;
            } else {
                println!(
                    "已保存 {}（{}）",
                    saved["name"].as_str().unwrap_or(""),
                    saved["id"].as_str().unwrap_or("")
                );
            }
        }
        "hide-agent" | "hide-harness" | "unhide-agent" | "unhide-harness" => {
            let hide = cmd.starts_with("hide");
            let Some(agent_id) = rest.first() else {
                return Err(AppError::Message(format!(
                    "用法: skills-manager {} <id> [--json]",
                    if hide { "hide-agent" } else { "unhide-agent" }
                )));
            };
            let mut json_output = false;
            for arg in &rest[1..] {
                match arg.as_str() {
                    "--json" => json_output = true,
                    other => return Err(AppError::Message(format!("未知参数: {other}"))),
                }
            }
            let id = agent_id.clone();
            let done = if hide {
                submit_with(&ctx, &crate::maintenance::HarnessHide { id }, json_output, || Ok(()))?
            } else {
                submit_with(&ctx, &crate::maintenance::HarnessUnhide { id }, json_output, || Ok(()))?
            };
            let Some(done) = done else {
                return Ok(());
            };
            let name = done["name"].as_str().unwrap_or(agent_id);
            if json_output {
                print_json(&done)?;
            } else if hide {
                println!("已隐藏 {name}，文件与配置已保留；恢复显示：unhide-agent \"{agent_id}\"");
            } else {
                println!("已恢复显示 {name}");
            }
        }
        "harness-presets" | "presets" => {
            let include_hidden = rest.iter().any(|arg| arg == "--include-hidden");
            let presets = service.list_harness_presets_with(include_hidden)?;
            if rest.iter().any(|arg| arg == "--json") {
                print_json(&presets)?;
            } else {
                let main: Vec<_> = presets.iter().filter(|preset| preset.in_main_list).collect();
                let menu: Vec<_> = presets
                    .iter()
                    .filter(|preset| !preset.in_main_list && !preset.hidden)
                    .collect();
                let hidden: Vec<_> = presets.iter().filter(|preset| preset.hidden).collect();
                println!("主列表中的预设 Harness ({} 个):", main.len());
                for preset in &main {
                    println!("- {} [{}]", preset.name, serde_json::to_string(&preset.status)?.trim_matches('"'));
                    println!("  技能目录: {}", preset.skills_path.as_deref().unwrap_or("无"));
                    for entry in &preset.mcp.entries {
                        let path = entry.config_path.as_deref().unwrap_or("无");
                        let note = entry.reason.as_ref().map(|reason| format!("（只读：{reason}）"));
                        let label = if entry.label.is_empty() { String::new() } else { format!("（{}）", entry.label) };
                        println!("  MCP 配置{label}: {path}{}", note.unwrap_or_default());
                    }
                    if preset.mcp.entries.is_empty() {
                        let path = preset.mcp_config_path.as_deref().unwrap_or("无");
                        let note = preset.mcp.reason.as_ref().map(|reason| format!("（{reason}）"));
                        println!("  MCP 配置: {path}{}", note.unwrap_or_default());
                    }
                    if let Some(message) = &preset.message {
                        println!("  异常: {}", message);
                    }
                }
                println!("「添加」菜单中的预设 Harness（未检测到，可用 add-agent 手动添加，{} 个）:", menu.len());
                for preset in &menu {
                    println!("- {} [{}]", preset.name, serde_json::to_string(&preset.status)?.trim_matches('"'));
                    println!("  默认技能目录: {}", preset.skills_path.as_deref().unwrap_or("无"));
                }
                if include_hidden {
                    println!("已隐藏的预设 Harness（可用 unhide-agent 恢复，{} 个）:", hidden.len());
                    for preset in &hidden {
                        println!("- {} [{}]", preset.name, preset.agent_ids.join("、"));
                    }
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
                let mut shown = serde_json::to_value(&insp.mcp_servers)?;
                external_view::value(&mut shown);
                for m in serde_json::from_value::<Vec<crate::models::DetectedMcpInfo>>(shown)? {
                    println!("  - {} (命令: {:?} {:?})", m.name, m.command, m.args);
                }
            }
        }
        "install" => {
            const USAGE: &str = "用法: skills-manager install <来源> [--target <Agent ID>...] [--json]；不带 --target 只入库";
            let mut source = None;
            let mut targets = Vec::new();
            let mut json = false;
            let mut idx = 0;
            while idx < rest.len() {
                match rest[idx].as_str() {
                    "--target" | "-t" => {
                        idx = take_targets(rest, idx, &mut targets)?;
                        continue;
                    }
                    "--no-hub" => {
                        return Err(AppError::Message("已取消仅本机安装；Skill 必须先入库。".into()));
                    }
                    // 旧参数：入库总会发生、不再交互提问；同名不同内容一律拒绝，不再按策略覆盖或改名。
                    "--to-hub" | "--non-interactive" | "-y" => {}
                    "--conflict" => idx += 1,
                    "--json" => json = true,
                    value if value.starts_with('-') || source.is_some() => {
                        return Err(AppError::Message(format!("未知参数：{value}；{USAGE}")));
                    }
                    value => source = Some(value),
                }
                idx += 1;
            }
            let Some(source) = source else {
                return Err(AppError::Message(USAGE.into()));
            };
            match crate::legacy_entry::install(&ctx, source, &targets, None)? {
                crate::legacy_entry::Install::Import(op) => {
                    if run_library_import(&ctx, &op, json)? && !json {
                        println!("只加入了资源库，没有装到任何 Harness；验证后加 --target <Agent ID> 再运行即可安装");
                    }
                }
                crate::legacy_entry::Install::Distribute(op) => {
                    run_legacy_distribution(&ctx, &op, json)?
                }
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
                let op = crate::maintenance::HarnessVerify {
                    id: agent_id.clone(),
                    skill,
                    result,
                    note,
                };
                let Some(saved) = submit_with(&ctx, &op, json_output, || Ok(()))? else {
                    return Ok(());
                };
                saved
            } else {
                service.harness_verification(agent_id, skill.as_deref())?
            };
            if json_output {
                print_json(&verification)?;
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
            const USAGE: &str = "用法: skills-manager uninstall <Skill> [--target <Agent ID>...] [--all] [--json]";
            let mut skill = None;
            let mut targets = Vec::new();
            let mut all = false;
            let mut json = false;
            let mut idx = 0;
            while idx < rest.len() {
                match rest[idx].as_str() {
                    "--target" | "-t" => {
                        idx = take_targets(rest, idx, &mut targets)?;
                        continue;
                    }
                    "--all" => all = true,
                    "--json" => json = true,
                    value if value.starts_with('-') || skill.is_some() => {
                        return Err(AppError::Message(format!("未知参数：{value}；{USAGE}")));
                    }
                    value => skill = Some(value),
                }
                idx += 1;
            }
            let Some(skill) = skill else {
                return Err(AppError::Message(USAGE.into()));
            };
            let targets = (!targets.is_empty()).then_some(targets.as_slice());
            match crate::legacy_entry::uninstall(&ctx, skill, targets, all)? {
                Some(op) => run_legacy_distribution(&ctx, &op, json)?,
                None if json => print_json(&serde_json::json!({"skill": skill, "status": "notFound"}))?,
                None => println!("未找到技能 '{}'，可能未安装或已卸载。", skill),
            }
        }
        "sync" => {
            service.ensure_legacy_sync_active()?;
            println!("正在触发多设备云同步...");
            let status = service.sync_now()?;
            println!("✓ 同步执行完成: 设备 ID: {}", status.device_id);
            if status.pending_conflicts > 0 {
                println!("! 存在 {} 个待处理的同步冲突，请在桌面端查看并解决。", status.pending_conflicts);
            }
        }
        "scan-mcp" => {
            let json_output = rest.iter().any(|arg| arg == "--json");
            let (candidates, warnings) = service.scan_mcp_import_candidates()?;
            if json_output {
                let result = crate::mcp_library::McpScanResult {
                    candidates: candidates.iter().map(Into::into).collect(),
                    warnings,
                };
                print_json(&result)?;
            } else {
                println!("扫描到的 MCP 服务候选（共 {} 个）:", candidates.len());
                for candidate in &candidates {
                    let sources: Vec<String> = candidate
                        .sources
                        .iter()
                        .map(|source| source.harness_name.clone())
                        .collect();
                    println!(
                        "  {} [{}] 来源: {}",
                        candidate.id,
                        candidate.prepared.transport,
                        sources.join(", ")
                    );
                    if !candidate.prepared.secrets.is_empty() {
                        println!("    密钥字段: {}", candidate.prepared.secrets.join(", "));
                    }
                    if !candidate.prepared.local_paths.is_empty() {
                        println!(
                            "    本机路径字段: {}",
                            candidate.prepared.local_paths.join(", ")
                        );
                    }
                    let status = match candidate.library.as_str() {
                        "same" => "已在资源库",
                        "conflict" => "同名不同配置",
                        _ => "不在资源库",
                    };
                    println!("    资源库状态: {status}");
                }
                for warning in &warnings {
                    println!("! {}", external_view::error_text(warning));
                }
            }
        }
        "import-mcp" => {
            let json_output = rest.iter().any(|arg| arg == "--json");
            let mut selections: Vec<(String, Option<String>)> = Vec::new();
            let mut idx = 0;
            while idx < rest.len() {
                match rest[idx].as_str() {
                    "--select" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--select 需要提供候选 id".into()));
                        }
                        let raw = rest[idx].clone();
                        let (id, rename) = match raw.split_once('=') {
                            Some((id, rename)) => (id.to_string(), Some(rename.to_string())),
                            None => (raw, None),
                        };
                        selections.push((id, rename));
                    }
                    "--json" => {}
                    other => return Err(AppError::Message(format!("未知参数: {other}"))),
                }
                idx += 1;
            }
            let op = crate::maintenance::McpImport { selections };
            let Some(outcome) = submit_with(&ctx, &op, json_output, || Ok(()))? else {
                return Ok(());
            };
            if json_output {
                print_json(&outcome)?;
            } else {
                if !outcome.imported.is_empty() {
                    println!("已导入: {}", outcome.imported.join(", "));
                }
                if !outcome.unchanged.is_empty() {
                    println!("未改动（已在资源库）: {}", outcome.unchanged.join(", "));
                }
            }
        }
        "add-library-mcp" => {
            let json_output = rest.iter().any(|arg| arg == "--json");
            let mut config_text: Option<String> = None;
            let mut file_path: Option<String> = None;
            let mut idx = 0;
            while idx < rest.len() {
                match rest[idx].as_str() {
                    "--config" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--config 需要提供 JSON 文本".into()));
                        }
                        config_text = Some(rest[idx].clone());
                    }
                    "--file" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--file 需要提供路径".into()));
                        }
                        file_path = Some(rest[idx].clone());
                    }
                    "--json" => {}
                    other => return Err(AppError::Message(format!("未知参数: {other}"))),
                }
                idx += 1;
            }
            let text = match (config_text, file_path) {
                (Some(text), None) => text,
                (None, Some(path)) => std::fs::read_to_string(&path)
                    .map_err(|e| AppError::Message(format!("无法读取文件 {path}: {e}")))?,
                (None, None) => {
                    return Err(AppError::Message(
                        "用法: skills-manager add-library-mcp (--config <JSON 文本> | --file <路径>) [--json]".into(),
                    ));
                }
                (Some(_), Some(_)) => {
                    return Err(AppError::Message("--config 与 --file 只能二选一".into()));
                }
            };
            let op = crate::maintenance::McpAdd { config: text };
            let Some(outcome) = submit_with(&ctx, &op, json_output, || Ok(()))? else {
                return Ok(());
            };
            if json_output {
                print_json(&outcome)?;
            } else {
                if !outcome.imported.is_empty() {
                    println!("已添加: {}", outcome.imported.join(", "));
                }
                if !outcome.unchanged.is_empty() {
                    println!("未改动（已在资源库）: {}", outcome.unchanged.join(", "));
                }
            }
        }
        "list-library-mcp" => {
            let json_output = rest.iter().any(|arg| arg == "--json");
            let servers = service.list_library_mcp_servers()?;
            if json_output {
                print_json(&servers)?;
            } else {
                println!("资源库中的 MCP 服务（共 {} 个）:", servers.len());
                for server in &servers {
                    println!(
                        "  {} [{}] 密钥字段 {} 个，本机路径字段 {} 个",
                        server.server.name,
                        server.server.transport,
                        server.server.secrets.len(),
                        server.server.local_paths.len()
                    );
                    let pending = server.missing_secrets.len() + server.missing_local_paths.len();
                    if pending > 0 {
                        println!("    待填写 {pending} 项");
                    }
                }
            }
        }
        "library-mcp-fill" => {
            let json_output = rest.iter().any(|arg| arg == "--json");
            let Some(name) = rest.first().filter(|arg| !arg.starts_with("--")) else {
                return Err(AppError::Message(
                    "用法: skills-manager library-mcp-fill <服务> [--secret <字段>=<环境变量名>]... [--local <字段>=<值>]... [--json]".into(),
                ));
            };
            let mut secrets = std::collections::BTreeMap::new();
            let mut local_paths = std::collections::BTreeMap::new();
            let mut idx = 1;
            while idx < rest.len() {
                match rest[idx].as_str() {
                    "--secret" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message(
                                "--secret 需要提供 <字段>=<环境变量名>".into(),
                            ));
                        }
                        let Some((field, env_name)) = rest[idx].split_once('=') else {
                            return Err(AppError::Message(
                                "--secret 需要 <字段>=<环境变量名> 形式".into(),
                            ));
                        };
                        if field.is_empty() || env_name.is_empty() {
                            return Err(AppError::Message(
                                "--secret 的字段与环境变量名不能为空".into(),
                            ));
                        }
                        let value = std::env::var(env_name)
                            .ok()
                            .filter(|value| !value.is_empty())
                            .ok_or_else(|| {
                                AppError::Message(format!("环境变量 {env_name} 不存在或为空"))
                            })?;
                        secrets.insert(field.to_string(), value);
                    }
                    "--local" => {
                        idx += 1;
                        if idx >= rest.len() {
                            return Err(AppError::Message("--local 需要提供 <字段>=<值>".into()));
                        }
                        let Some((field, value)) = rest[idx].split_once('=') else {
                            return Err(AppError::Message("--local 需要 <字段>=<值> 形式".into()));
                        };
                        if field.is_empty() {
                            return Err(AppError::Message("--local 的字段不能为空".into()));
                        }
                        local_paths.insert(field.to_string(), value.to_string());
                    }
                    "--json" => {}
                    other => return Err(AppError::Message(format!("未知参数: {other}"))),
                }
                idx += 1;
            }
            if secrets.is_empty() && local_paths.is_empty() {
                return Err(AppError::Message(
                    "至少需要提供一个 --secret 或 --local 填写项".into(),
                ));
            }
            let op = crate::maintenance::McpFill {
                name: name.clone(),
                secrets,
                local_paths,
            };
            let Some(outcome) = submit_with(&ctx, &op, json_output, || Ok(()))? else {
                return Ok(());
            };
            if json_output {
                print_json(&outcome)?;
            } else {
                println!(
                    "✓ 已填写 MCP 服务 '{}' 的 {} 项本机配置",
                    outcome.name,
                    outcome.filled.len()
                );
                let pending = outcome.missing_secrets.len() + outcome.missing_local_paths.len();
                if pending > 0 {
                    println!("  待填写 {pending} 项");
                }
            }
        }
        "remove-library-mcp" => {
            let json_output = rest.iter().any(|arg| arg == "--json");
            let Some(name) = rest.first().filter(|arg| !arg.starts_with("--")) else {
                return Err(AppError::Message(
                    "用法: skills-manager remove-library-mcp <服务> [--json]".into(),
                ));
            };
            for arg in &rest[1..] {
                if arg != "--json" {
                    return Err(AppError::Message(format!("未知参数: {arg}")));
                }
            }
            let op = crate::maintenance::McpRemove { name: name.clone() };
            let Some(removed) = submit_with(&ctx, &op, json_output, || Ok(()))? else {
                return Ok(());
            };
            if json_output {
                print_json(&removed)?;
            } else {
                println!(
                    "已从资源库删除 MCP 服务 {}（未改动任何 Harness 配置）",
                    removed.name
                );
                for entry in &removed.harness_impact {
                    println!(
                        "  仍写在 {}（{}）：本程序不会自动改动，如需移除请运行 {}",
                        entry["target"].as_str().unwrap_or(""),
                        entry["configPath"].as_str().unwrap_or(""),
                        entry["next"].as_str().unwrap_or("")
                    );
                }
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

/// 迁移前守卫：与桌面共用 library::service_gate。返回 Some(退出码) 时 main 直接退出，不构造 AppService。
pub fn enforce_migration_gate(command: Option<&str>) -> Option<i32> {
    let gate = crate::legacy_migration::LegacyLocations::from_env()
        .and_then(|loc| crate::library::service_gate(&loc));
    match gate {
        Ok(crate::library::ServiceGate::Ready) => None,
        Ok(crate::library::ServiceGate::MigrationPending) => {
            if command == Some("mcp") {
                return match crate::mcp_server::run_stdio_pending_migration() {
                    Ok(()) => Some(0),
                    Err(e) => {
                        print_error(&e);
                        Some(1)
                    }
                };
            }
            attach_console_if_needed(command);
            eprintln!(
                "[skills-manager] 错误: {}",
                crate::legacy_migration::PENDING_MIGRATION_MESSAGE
            );
            Some(1)
        }
        Err(e) => {
            attach_console_if_needed(command);
            print_error(&e);
            Some(1)
        }
    }
}

pub fn print_help() {
    println!("Skills Manager CLI & MCP - 集中管理与同步 Agent Skills 和 MCP 服务\n");
    println!("用法:");
    println!("  skills-manager                  启动桌面 GUI 界面");
    println!("  skills-manager mcp              以 MCP Server 模式运行 (stdio 协议，供 Agent 调用)");
    println!("  <写命令> --confirm-code <码>    写命令第一次只显示预览和一次性确认码；原命令加上它再运行一次才执行（--yes 不能代替）");
    println!("  skills-manager change-requests  列出须本人在桌面工作台批准的申请（只读，支持 --json）");
    println!("  skills-manager change-request <编号> 查看一个申请的预览、原因与结果（只读，支持 --json）");
    println!("  skills-manager list-agents      列出所有受管理的 Agent 与中枢目录（支持 --json，--include-hidden 连同已隐藏的）");
    println!("  skills-manager harness-presets  列出预设 Harness 的主列表与添加菜单（别名 presets，支持 --json/--include-hidden）");
    println!("  skills-manager add-agent <type> 添加预设或 custom Harness（别名 add-harness，可用 --name/--path/--mcp-config/--mcp-format）");
    println!("  skills-manager edit-agent <id>  编辑自定义 Harness（别名 edit-harness，支持 --no-mcp/--json）");
    println!("  skills-manager hide-agent <id>  隐藏 Harness，文件与配置都保留（别名 hide-harness，支持 --json）");
    println!("  skills-manager unhide-agent <id> 恢复显示已隐藏的 Harness（别名 unhide-harness，支持 --json）");
    println!("  skills-manager verify-harness <id> 显示或记录自定义 Harness 人工验收（别名 verify，支持 --json）");
    println!("  skills-manager list-skills      列出所有已安装技能及状态");
    println!("  skills-manager inspect <source> 探测 GitHub 仓库或本地目录中的 Skills/MCP");
    println!("  skills-manager install <来源>   旧命令：把技能入库；加 --target <Agent ID> 时分发已入库的同一份内容（先预览再确认）");
    println!("    --target <id...>              指定目标 Agent ID（先用 list-agents 查询）");
    println!("    --to-hub                      兼容旧用法；Skill 始终先保存到中枢");
    println!("    --conflict <overwrite|skip|rename> 冲突策略");
    println!("    --non-interactive, -y         非交互模式");
    println!("  skills-manager uninstall <Skill> 旧命令：移除本程序安装的副本（先预览再确认）");
    println!("  skills-manager sync             立即触发多设备技能云同步");
    println!("  skills-manager migration-preview 备份旧版数据并显示迁移预览（不做任何改动）");
    println!("    --json                        以 JSON 输出预览");
    println!("  skills-manager migration-confirm --preview-id <id> 确认迁移并初始化新版资源库");
    println!("    --decide <旧目录名>=<history|variant|separate>  指定一份同名待决定技能的处理方式（可重复）");
    println!("    --json                        以 JSON 输出结果");
    println!("  skills-manager migration-status 显示新版资源库迁移状态");
    println!("    --json                        以 JSON 输出状态");
    println!("  skills-manager migration-rollback [--yes] 回退到迁移备份时的旧版数据与旧中枢");
    println!("    --json                        以 JSON 输出计划或结果");
    println!("  skills-manager library-list     列出新版资源库的 Skill、版本与修订");
    println!("    --json                        以 JSON 输出列表");
    println!("  skills-manager library-show <名称> 显示一个资源库 Skill 的详情");
    println!("    --json                        以 JSON 输出详情");
    println!("  skills-manager library-add <文件夹> 将文件夹作为新修订入库");
    println!("    --skill <已有 Skill 名>        归入指定 Skill");
    println!("    --json                        以 JSON 输出结果");
    println!("  skills-manager library-verify <修订> --target <目标> 验证修订能否被目标隔离加载");
    println!("    --manual passed|failed        记录自定义 Harness 的人工验收结果");
    println!("    --note <说明>                 人工验收备注");
    println!("    --json                        以 JSON 输出结果");
    println!("  skills-manager library-history <名称> 显示一个资源库 Skill 的版本历史（只读，支持 --variant/--json）");
    println!("  skills-manager library-recommend <名称> 手动改选变体的推荐版本（只改资源库，不动 Harness）");
    println!("    --variant <变体>               指定变体（默认 general）");
    println!("    --version <版本>               设为推荐的版本");
    println!("    --revision <修订>              设为推荐的修订（可为唯一前缀）");
    println!("    --json                        以 JSON 输出结果");
    println!("  skills-manager library-scan <来源> 扫描可导入技能（只读，支持 --json）");
    println!(
        "  skills-manager library-compare <来源> [--select <路径>]... 比较同名技能差异（只读，支持 --json）"
    );
    println!(
        "  skills-manager library-import <来源> --select <路径>... 导入勾选技能（支持 --json）"
    );
    println!(
        "    --decide <路径>=<history|variant|separate>[:<名称>]  确认同名技能的处理方式（可重复）"
    );
    println!("  skills-manager harness-scan     扫描各 Harness 中尚未管理的技能（只读，支持 --json）");
    println!("  skills-manager harness-takeover --select <id>... 接管勾选技能（支持 --json）");
    println!(
        "    --decide <id>=<history|variant|separate>[:<名称>]  确认接管同名技能的处理方式（可重复）"
    );
    println!("  skills-manager library-categories 列出分类与计数（支持 --json）");
    println!("  skills-manager library-category-add <名称> 新增分类（支持 --json）");
    println!(
        "  skills-manager library-category-rename <旧名称> <新名称> 重命名分类（支持 --json）"
    );
    println!("  skills-manager library-category-delete <名称> [--yes] 删除分类（不影响 Skill 本身，支持 --json）");
    println!("  skills-manager library-category-set <Skill> (--category <分类>... | --none) 手动设置分类并锁定（支持 --json）");
    println!("  skills-manager library-category-unlock <Skill> 解锁分类（支持 --json）");
    println!("  skills-manager library-delete <Skill> [--variant <变体> [--version <版本>]] 删除 Skill 或版本到回收站（不改动 Harness，支持 --json）");
    println!("    library-list 可用 --category <分类> 或 --uncategorized 筛选");
    println!("  skills-manager draft-import <文件夹> 将外部文件夹导入为可编辑草稿");
    println!("    --json                        以 JSON 输出草稿");
    println!("  skills-manager draft-list       列出草稿并执行过期提醒/清理");
    println!("    --json                        以 JSON 输出草稿与清理结果");
    println!("  skills-manager draft-show <id>  显示草稿文件、验证状态与入库阻塞原因");
    println!("    --json                        以 JSON 输出详情");
    println!("  skills-manager draft-create --from <修订> 从资源库修订创建可编辑草稿");
    println!("    --json                        以 JSON 输出草稿");
    println!("  skills-manager draft-verify <id> --target <目标> 验证草稿当前内容");
    println!("    --manual passed|failed        记录自定义 Harness 的人工验收结果");
    println!("    --note <说明>                 人工验收备注");
    println!("    --json                        以 JSON 输出结果");
    println!("  skills-manager draft-promote <id> 将通过验证的草稿入库");
    println!("    --skill <已有 Skill 名>        归入指定 Skill");
    println!("    --variant <名>                入库为指定变体");
    println!("    --target <目标>               专用变体目标（可重复）");
    println!("    --json                        以 JSON 输出结果");
    println!("  skills-manager library-ai-config    显示或保存 AI 自动分类接口配置（密钥只从环境变量读取，支持 --json）");
    println!("  skills-manager library-ai-review    列出 AI 分类待审项（支持 --json）");
    println!("  skills-manager library-ai-approve <Skill> 批准 AI 分类待审并锁定（支持 --json）");
    println!("  skills-manager library-ai-dismiss <Skill> 忽略 AI 分类待审（支持 --json）");
    println!("  skills-manager library-ai-classify [Skill...] 手动执行 AI 分类（支持 --json）");
    println!("  skills-manager library-sync-config  显示或保存新版 S3 同步配置（凭据只从环境变量读取，支持 --json）");
    println!("  skills-manager library-sync-test    测试新版同步地址、凭据与桶权限（支持 --json）");
    println!("  skills-manager library-sync         手动执行一次新版资源库同步（先拉后推，支持 --json）");
    println!("  skills-manager library-sync-status  查看新版同步状态与待确认敏感内容（支持 --json）");
    println!("  skills-manager library-sync-decide <修订> (--exclude | --not-sensitive) 记录敏感内容决定（支持 --json）");
    println!("  skills-manager library-sync-watch   前台运行新版自动同步（长期运行直到进程结束，支持 --json）");
    println!("  skills-manager library-install <Skill> --target <目标>... 预览资源库 Skill 到本机 Harness 的安装/更新");
    println!("    --variant <目标>=<变体>        手动选择或试用变体（可重复）");
    println!("    --preview-id <编号>            确认执行预览中的勾选项");
    println!("    --select/--deselect <项>       调整勾选项（可重复）");
    println!("    --json                        以 JSON 输出预览或结果");
    println!("  skills-manager library-installs [--skill <名>] 列出本机 Harness、安装记录与未登记的本地副本");
    println!("    --json                        以 JSON 输出列表");
    println!("  skills-manager library-distribute <Skill> [--target <目标>]... [--remove <目标>]... [--replace <目标>]... 统一预览安装、更新、移除与替换");
    println!("    参数与 library-install 相同；确认也使用 --preview-id");
    println!("  skills-manager harness-category-link <目标> <分类>... 添加 Harness 分类关联（支持 --json）");
    println!("  skills-manager harness-category-unlink <目标> <分类>... 移除 Harness 分类关联（支持 --json）");
    println!("  skills-manager harness-category-links [--target <目标>] 列出 Harness 分类关联（支持 --json）");
    println!("  skills-manager library-link-distribute [--target <目标>]... 预览关联分类建议的 Skill 分发");
    println!("    --preview-id <编号>            确认执行预览中的勾选项");
    println!("    --select/--deselect <项>       调整勾选项（可重复）");
    println!("  skills-manager stale-records-clean 列出旧版状态里目标已不存在的记录，备份 state.json 后清理（支持 --json）");
    println!("  skills-manager library-takeover-register 列出全部已接管、待登记的副本并批量登记（支持 --json）");
    println!("    --preview-id <编号> --all      登记全部可登记的；也可用 --select/--deselect <项> 逐个勾选");
    println!("  skills-manager library-install-keep <Skill> --target <目标> 手动保留安装，不受关联变化影响（支持 --json）");
    println!("  skills-manager library-install-unkeep <Skill> --target <目标> 取消手动保留（支持 --json）");
    println!("  skills-manager library-update [--skill <名>]... [--target <目标>]... 批量更新跟随推荐的本机安装");
    println!(
        "  skills-manager library-pin <Skill> --target <目标>... 把本机安装固定在当前或指定修订"
    );
    println!("  skills-manager library-unpin <Skill> --target <目标>... 取消固定并恢复跟随推荐");
    println!("  skills-manager library-rollback <Skill> --target <目标>... (--version <版本> | --revision <修订>) 回退到旧版本并固定");
    println!(
        "    以上版本操作均先预览，加 --preview-id <编号> 确认，支持 --select/--deselect 与 --json"
    );
    println!("  skills-manager library-trash     列出回收站项与保护状态（支持 --json）");
    println!("  skills-manager library-devices   查看参与同步的设备（匿名，支持 --json）");
    println!("  skills-manager library-device-retire <设备ID或唯一前缀>  退役设备（支持 --json）");
    println!("  skills-manager library-purge     预览到期回收站清理；--preview-id <编号> 确认（支持 --json）");
    println!("  skills-manager library-trash-restore <id> 恢复回收站项（支持 --json）");
    println!("  skills-manager library-state-history (--skill <Skill> | --mcp <服务>) 查看状态历史（支持 --json）");
    println!("  skills-manager library-state-restore <条目id> 恢复到任一早期状态（支持 --json）");
    println!("  skills-manager library-sync-conflicts 列出同步冲突（支持 --json）");
    println!("  skills-manager library-sync-conflict <id> 查看单个同步冲突详情（支持 --json）");
    println!("  skills-manager library-sync-resolve <id> (--local | --remote [<设备>] | --keep | --delete | --decide <选择>) 解决同步冲突（支持 --json）");
    println!("  skills-manager library-local-edits [--skill <名>] 列出本机修改、自管项与差异（只读，支持 --json）");
    println!("  skills-manager library-local-keep <Skill> --target <目标> 保留本机修改并转为本机自管（支持 --json）");
    println!("  skills-manager library-local-save <Skill> --target <目标> 把本机修改存回待验证草稿（支持 --json）");
    println!("  skills-manager library-revision-import <修订> 把被直接修改的修订导入为草稿（支持 --json）");
    println!("  skills-manager library-revision-restore <修订> [--preview-id <编号>] 恢复被直接修改的修订（支持 --json）");
    println!("  skills-manager library-upstream-check [--skill <名>]... 检查上游更新并可批量确认");
    println!("    --preview-id <编号>            确认执行预览中的勾选项，支持 --select/--deselect 与 --json");
    println!("  skills-manager scan-mcp         扫描各 Harness 已配置的 MCP 服务并列出合并候选（只读，支持 --json）");
    println!("  skills-manager import-mcp --select <候选>[=<新名称>]... 导入扫描候选到 MCP 资源库（支持 --json）");
    println!("  skills-manager add-library-mcp (--config <JSON> | --file <路径>) 手填 JSON 添加 MCP 服务到资源库（支持 --json）");
    println!("  skills-manager list-library-mcp 列出 MCP 资源库中的服务（支持 --json）");
    println!("  skills-manager library-mcp-fill <服务> [--secret <字段>=<环境变量名>]... [--local <字段>=<值>]... 填写 MCP 本机密钥与路径（支持 --json）");
    println!("  skills-manager remove-library-mcp <服务> 从资源库删除 MCP 服务（不改动 Harness 配置，支持 --json）");
    println!("  skills-manager library-mcp-distribute (--target <服务>=<目标>)... [--preview-id <编号>] 预览并确认分发 MCP 服务（支持 --json）");
    println!("  skills-manager library-mcp-backups 列出改写工具 MCP 配置前的加密备份（只读，支持 --json）");
    println!("  skills-manager library-mcp-restore <备份编号> 把工具的配置恢复到一份备份（支持 --json）");
    println!("  skills-manager maintenance-skills 查看内置维护 Skill 在各 Harness 的安装状态与版本（只读，支持 --json）");
    println!("  skills-manager maintenance-skills-distribute [--target <维护 Skill>=<目标>]... [--remove <维护 Skill>=<目标>]... 预览并确认安装、升级或移除；不带目标时预览全部可升级项（支持 --json）");
}

fn library_origin_text(origins: &[crate::library::LibraryOrigin]) -> String {
    let mut legacy_dirs: Vec<&str> = origins
        .iter()
        .filter_map(|origin| origin.legacy_dir.as_deref())
        .collect();
    legacy_dirs.sort();
    let mut parts = Vec::new();
    if !legacy_dirs.is_empty() {
        parts.push(format!("旧版目录 {}", legacy_dirs.join("、")));
    }
    for folder in origins.iter().filter_map(|origin| origin.folder.as_deref()) {
        parts.push(format!("文件夹 {folder}"));
    }
    for source in origins.iter().filter_map(|origin| origin.source.as_ref()) {
        let relative = source.relative_path.as_deref().unwrap_or(".");
        let mut text = format!("Git {} · {relative}", source.source_url);
        if source.git_ref.is_some() || source.commit.is_some() {
            let reference = source.git_ref.as_deref().unwrap_or("默认分支");
            let commit = source
                .commit
                .as_deref()
                .map(|commit| commit.chars().take(12).collect::<String>())
                .unwrap_or_else(|| "未知提交".to_string());
            text.push_str(&format!("（{reference} @ {commit}）"));
        }
        parts.push(text);
    }
    for archive in origins.iter().filter_map(|origin| origin.archive.as_ref()) {
        let entry = archive.entry.as_deref().unwrap_or(".");
        parts.push(format!("ZIP {} · {entry}", archive.path));
    }
    for base in origins.iter().filter_map(|origin| origin.derived_from.as_deref()) {
        let short: String = base.trim_start_matches("sha256:").chars().take(12).collect();
        parts.push(format!("改自修订 {short}"));
    }
    if parts.is_empty() {
        "来源未知".to_string()
    } else {
        parts.join("、")
    }
}

fn library_integrity_marker(
    revision: &crate::library_revisions::LibraryRevisionEntry,
) -> &'static str {
    match revision.integrity {
        crate::library_revisions::RevisionIntegrity::Ok => "",
        crate::library_revisions::RevisionIntegrity::Mismatch => "  [指纹不符，不可分发]",
        crate::library_revisions::RevisionIntegrity::Missing => "  [修订缺失，不可分发]",
    }
}

fn library_protection_marker(
    revision: &crate::library_revisions::LibraryRevisionEntry,
) -> &'static str {
    if revision.write_protected == Some(false)
        && revision.integrity != crate::library_revisions::RevisionIntegrity::Missing
    {
        "  [未完全受只读保护，请勿直接修改]"
    } else {
        ""
    }
}

/// 只读列出新版资源库；资源库未初始化时报错（迁移前由守卫先行拒绝，全新安装会先初始化空资源库）。
pub fn library_list(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-list"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut category: Option<String> = None;
    let mut uncategorized = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--category" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --category 的值".into()));
                };
                category = Some(value.clone());
            }
            "--uncategorized" => uncategorized = true,
            other => {
                return Err(AppError::Message(format!("未知参数：{other}")));
            }
        }
        index += 1;
    }
    if category.is_some() && uncategorized {
        return Err(AppError::Message(
            "--category 与 --uncategorized 只能二选一".into(),
        ));
    }
    let filter = if uncategorized {
        crate::library_categories::CategoryFilter::Uncategorized
    } else if let Some(name) = category {
        crate::library_categories::CategoryFilter::Category(name)
    } else {
        crate::library_categories::CategoryFilter::All
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let listing = crate::library_categories::list_library_filtered(&locations, &filter)?;
    if json {
        print_json(&listing)?;
        return Ok(());
    }
    println!(
        "新版资源库：{}（共 {} 个 Skill）",
        listing.path.as_deref().unwrap_or(""),
        listing.skills.len()
    );
    for skill in &listing.skills {
        let categories = if skill.categories.is_empty() {
            "无".to_string()
        } else {
            skill
                .categories
                .iter()
                .map(|category| {
                    if category.locked {
                        format!("{}（锁定）", category.name)
                    } else {
                        category.name.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join("、")
        };
        println!("{}  分类：{}", skill.name, categories);
        for variant in &skill.variants {
            println!("  变体 {}", variant.name);
            for version in &variant.versions {
                let inferred = if version.version_inferred {
                    "（推断）"
                } else {
                    ""
                };
                println!("    版本 {}{}", version.version, inferred);
                for revision in &version.revisions {
                    println!(
                        "      修订 {}  入库 {}  来源 {}{}",
                        revision.revision,
                        revision.imported_at,
                        library_origin_text(&revision.origins),
                        library_integrity_marker(revision)
                    );
                }
            }
        }
    }
    Ok(())
}

/// 只读显示一个资源库 Skill 的分类、变体、版本、修订与来源。
pub fn library_show(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-show"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut name: Option<String> = None;
    for arg in args {
        if arg == "--json" {
            continue;
        }
        if arg.starts_with('-') {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
        if name.is_some() {
            return Err(AppError::Message(format!("多余的名称参数：{arg}")));
        }
        name = Some(arg.clone());
    }
    let Some(name) = name else {
        return Err(AppError::Message(
            "用法: skills-manager library-show <名称> [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let detail = crate::library_revisions::show_library_skill(&locations, &name)?;
    if json {
        print_json(&detail)?;
        return Ok(());
    }
    let categories = if detail.categories.is_empty() {
        "无".to_string()
    } else {
        detail
            .categories
            .iter()
            .map(|category| {
                if category.locked {
                    format!("{}（锁定）", category.name)
                } else {
                    category.name.clone()
                }
            })
            .collect::<Vec<_>>()
            .join("、")
    };
    println!("{}  分类：{}", detail.name, categories);
    for variant in &detail.variants {
        println!("  变体 {}", variant.name);
        if let Some(recommended) = &variant.recommended {
            let mode_text = match recommended.mode {
                crate::library::RecommendationMode::Auto => "首个版本自动推荐".to_string(),
                crate::library::RecommendationMode::Manual => {
                    format!("手动改选于 {}", recommended.set_at)
                }
            };
            println!(
                "    推荐 {} {}（{}）",
                recommended.version, recommended.revision, mode_text
            );
        }
        for version in &variant.versions {
            let inferred = if version.version_inferred {
                "（推断）"
            } else {
                ""
            };
            println!("    版本 {}{}", version.version, inferred);
            for revision in &version.revisions {
                let recommended_marker = if variant
                    .recommended
                    .as_ref()
                    .is_some_and(|entry| entry.revision == revision.revision)
                {
                    "（推荐）"
                } else {
                    ""
                };
                println!(
                    "      修订 {}  入库 {}  来源 {}{}{}{}",
                    revision.revision,
                    revision.imported_at,
                    library_origin_text(&revision.origins),
                    library_integrity_marker(revision),
                    library_protection_marker(revision),
                    recommended_marker
                );
                if let Some(files) = &revision.files {
                    for file in files {
                        println!("        文件 {}（{} 字节）", file.path, file.size);
                    }
                }
                if let Some(verifications) = &revision.verifications {
                    for verification in verifications {
                        let record = &verification.record;
                        let status = verification_status_text(&record.status);
                        let method = if record.method == "manual" {
                            "人工"
                        } else {
                            "自动"
                        };
                        let unconfigured = if verification.target_configured {
                            ""
                        } else {
                            "（本机未配置）"
                        };
                        println!(
                            "        验证 {}（{}）：{}（{}，{}）{}",
                            record.target,
                            record.target_name,
                            status,
                            method,
                            record.recorded_at,
                            unconfigured
                        );
                    }
                }
                if let Some(pending_targets) = &revision.pending_targets {
                    if !pending_targets.is_empty() {
                        let text = pending_targets
                            .iter()
                            .map(|pending| {
                                let unconfigured = if pending.target_configured {
                                    ""
                                } else {
                                    "（本机未配置）"
                                };
                                format!(
                                    "{}（{}）{}",
                                    pending.target_name, pending.target, unconfigured
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("、");
                        println!("        待补验：{text}");
                    }
                }
                if let Some(distributable_to) = &revision.distributable_to {
                    if distributable_to.is_empty() {
                        println!("        可分发到：无（尚无通过验证的目标）");
                    } else {
                        let text = distributable_to
                            .iter()
                            .map(|target| {
                                let name = revision
                                    .verifications
                                    .as_ref()
                                    .and_then(|entries| {
                                        entries.iter().find(|entry| entry.record.target == *target)
                                    })
                                    .map(|entry| entry.record.target_name.as_str())
                                    .unwrap_or(target.as_str());
                                format!("{}（{}）", name, target)
                            })
                            .collect::<Vec<_>>()
                            .join("、");
                        println!("        可分发到：{text}");
                    }
                }
            }
        }
    }
    Ok(())
}

/// 将一个本地文件夹入库为内容寻址修订。
pub fn library_add(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-add"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut source: Option<String> = None;
    let mut skill: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--skill" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --skill 的值".into()));
                };
                skill = Some(value.clone());
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if source.is_some() {
                    return Err(AppError::Message(format!("多余的文件夹参数：{value}")));
                }
                source = Some(value.to_string());
            }
        }
        index += 1;
    }
    let Some(source) = source else {
        return Err(AppError::Message(
            "用法: skills-manager library-add <文件夹> [--skill <已有 Skill 名>] [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::LibraryAdd {
            source: std::path::PathBuf::from(source),
            skill,
        },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
        return Ok(());
    }
    let crate::maintenance::Classified {
        outcome,
        classification,
    } = outcome;
    if outcome.status == "duplicate" {
        println!("内容相同，已有修订 {}，未新增", outcome.revision);
    } else {
        println!("已入库新修订 {}", outcome.revision);
    }
    if let Some(report) = &classification {
        if let Some(summary) = crate::library_ai_classify::human_summary(report) {
            println!("{summary}");
        }
    }
    Ok(())
}

fn verification_status_text(status: &str) -> &str {
    match status {
        "passed" => "通过",
        "failed" => "未通过",
        "unverified" => "未验证",
        "pending" => "待人工验收",
        other => other,
    }
}

/// 验证一个资源库修订在指定目标中的隔离加载结果。
pub fn library_verify(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-verify"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut revision: Option<String> = None;
    let mut target: Option<String> = None;
    let mut manual: Option<String> = None;
    let mut note: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--target" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --target 的值".into()));
                };
                target = Some(value.clone());
            }
            "--manual" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --manual 的值".into()));
                };
                manual = Some(value.clone());
            }
            "--note" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --note 的值".into()));
                };
                note = Some(value.clone());
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if revision.is_some() {
                    return Err(AppError::Message(format!("多余的修订参数：{value}")));
                }
                revision = Some(value.to_string());
            }
        }
        index += 1;
    }
    let (Some(revision), Some(target)) = (revision, target) else {
        return Err(AppError::Message(
            "用法: skills-manager library-verify <修订> --target <目标> [--manual passed|failed] [--note <说明>] [--json]".into(),
        ));
    };
    if note.is_some() && manual.is_none() {
        return Err(AppError::Message("--note 只能配合 --manual 使用".into()));
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::LibraryVerify {
            revision,
            target,
            manual,
            note,
        },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
        return Ok(());
    }

    let record = &outcome.record;
    println!(
        "验证 {} × {}（{}）：{}",
        record.revision,
        record.target_name,
        record.target,
        verification_status_text(&record.status)
    );
    if record.structure.ok {
        println!("结构检查：通过");
    } else {
        println!("结构检查：未通过");
        for reason in &record.structure.reasons {
            println!("  - {reason}");
        }
    }
    let previous = record.content.previous_revision.as_deref().unwrap_or("无");
    if record.content.flags.is_empty() {
        println!(
            "内容检查（上一修订 {previous}）：无敏感文件、可执行文件或越界符号链接变化"
        );
    } else {
        println!("内容检查（上一修订 {previous}）：");
        for flag in &record.content.flags {
            let change = if flag.change == "added" {
                "新增"
            } else {
                "变化"
            };
            let kinds = flag
                .kinds
                .iter()
                .map(|kind| {
                    if kind == "sensitive" {
                        "敏感文件"
                    } else if kind == "outsideLink" {
                        "越界符号链接"
                    } else {
                        "可执行文件"
                    }
                })
                .collect::<Vec<_>>()
                .join("、");
            println!("  - [{change}] {}  {kinds}", flag.path);
        }
    }
    match record.load.status.as_str() {
        "recognized" => println!(
            "加载：{} 已识别技能 {}（{}）",
            record.target_name,
            record.load.skills.join("、"),
            record.load.harness_version.as_deref().unwrap_or("版本未知")
        ),
        "notRecognized" => println!("加载：未识别"),
        "unverified" => println!(
            "加载：未验证：{}",
            record.load.reason.as_deref().unwrap_or("原因未知")
        ),
        "skipped" => println!("加载：跳过（结构检查未通过）"),
        "manual" => println!("加载：人工验收"),
        other => println!("加载：{other}"),
    }
    if let Some(steps) = &outcome.steps {
        println!("人工验收步骤：");
        for (index, step) in steps.iter().enumerate() {
            println!("  {}. {step}", index + 1);
        }
    } else if !outcome.recorded {
        println!("已有确定结果，未覆盖");
    }
    Ok(())
}

/// 只读显示一个资源库 Skill 的版本历史：时间 版本 修订 来源 验证状态及推荐标记。
pub fn library_history(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-history"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut name: Option<String> = None;
    let mut variant: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--variant" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --variant 的值".into()));
                };
                variant = Some(value.clone());
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if name.is_some() {
                    return Err(AppError::Message(format!("多余的名称参数：{value}")));
                }
                name = Some(value.to_string());
            }
        }
        index += 1;
    }
    let Some(name) = name else {
        return Err(AppError::Message(
            "用法: skills-manager library-history <名称> [--variant <变体>] [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let history = crate::library_recommend::library_history(&locations, &name, variant.as_deref())?;
    if json {
        print_json(&history)?;
        return Ok(());
    }
    println!("{} 的版本历史：", history.skill);
    for variant in &history.variants {
        println!("  变体 {}", variant.name);
        for entry in &variant.history {
            let verification = match entry.verification.status {
                crate::library_recommend::VerificationStatus::Passed => "已验证",
                crate::library_recommend::VerificationStatus::Failed => "验证未通过",
                crate::library_recommend::VerificationStatus::Unverified => "未验证",
            };
            let targets = if entry.verification.targets.is_empty() {
                String::new()
            } else {
                let items = entry
                    .verification
                    .targets
                    .iter()
                    .map(|target| {
                        format!(
                            "{} {}",
                            target.target_name,
                            verification_status_text(&target.status)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("、");
                format!("（{items}）")
            };
            let recommended = if entry.recommended {
                "（推荐）"
            } else {
                ""
            };
            println!(
                "    {}  版本 {}  修订 {}  来源 {}  {}{}{}",
                entry.imported_at,
                entry.version,
                entry.revision,
                library_origin_text(&entry.origins),
                verification,
                targets,
                recommended
            );
        }
    }
    Ok(())
}

/// 手动改选一个变体的推荐版本：只写资源库索引，不动 Harness、state.json 或中枢。
pub fn library_recommend(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-recommend"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut name: Option<String> = None;
    let mut variant: Option<String> = None;
    let mut version: Option<String> = None;
    let mut revision: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--variant" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --variant 的值".into()));
                };
                variant = Some(value.clone());
            }
            "--version" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --version 的值".into()));
                };
                version = Some(value.clone());
            }
            "--revision" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --revision 的值".into()));
                };
                revision = Some(value.clone());
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if name.is_some() {
                    return Err(AppError::Message(format!("多余的名称参数：{value}")));
                }
                name = Some(value.to_string());
            }
        }
        index += 1;
    }
    let Some(name) = name else {
        return Err(AppError::Message(
            "用法: skills-manager library-recommend <名称> [--variant <变体>] [--version <版本>] [--revision <修订>] [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::Recommend {
            skill: name,
            variant,
            version,
            revision,
        },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
    } else if outcome.status == "unchanged" {
        println!(
            "推荐已是 {} {}，未做任何改动",
            outcome.recommended.version, outcome.recommended.revision
        );
    } else {
        println!(
            "已改选推荐为 {} {}（手动改选）",
            outcome.recommended.version, outcome.recommended.revision
        );
    }
    Ok(())
}

/// 打印一个技能的大依赖目录提示。
fn print_dependency_hint(dependencies: &[crate::library_import::DependencyDir]) {
    if dependencies.is_empty() {
        return;
    }
    let total: usize = dependencies.iter().map(|dir| dir.files).sum();
    let paths = dependencies
        .iter()
        .map(|dir| dir.path.as_str())
        .collect::<Vec<_>>()
        .join("、");
    println!(
        "  含 {total} 个依赖文件（{paths}），会随它一起收进资源库；不想带入请先在来源里去掉，本程序不会替你删"
    );
}

/// 只读扫描统一导入来源，列出名称、简介、位置与同名冲突；不写资源库。
pub fn library_scan(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-scan"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut source: Option<String> = None;
    for arg in args {
        match arg.as_str() {
            "--json" => {}
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if source.is_some() {
                    return Err(AppError::Message(format!("多余的来源参数：{value}")));
                }
                source = Some(value.to_string());
            }
        }
    }
    let Some(source) = source else {
        return Err(AppError::Message(
            "用法: skills-manager library-scan <来源> [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let scan = crate::library_import::scan_import(&locations, &source)?;
    if json {
        print_json(&scan)?;
        return Ok(());
    }
    for skill in &scan.skills {
        let description = skill.description.as_deref().unwrap_or("-");
        let existing = skill
            .existing_skill
            .as_ref()
            .map(|name| format!("（资源库已有同名 Skill「{name}」，需确认：library-compare 查看差异，library-import 加 --decide）"))
            .unwrap_or_default();
        println!(
            "[ ] {}  {}  {}{}",
            skill.path, skill.name, description, existing
        );
        println!("  来源 {}", skill.location);
        print_dependency_hint(&skill.dependencies);
    }
    println!("提示：library-import <来源> --select <路径>");
    Ok(())
}

/// 只读比较统一导入来源中的同名技能与各变体最新修订。
pub fn library_compare(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-compare"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut source: Option<String> = None;
    let mut selected = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--select" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --select 的值".into()));
                };
                selected.push(value.clone());
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if source.is_some() {
                    return Err(AppError::Message(format!("多余的来源参数：{value}")));
                }
                source = Some(value.to_string());
            }
        }
        index += 1;
    }
    let Some(source) = source else {
        return Err(AppError::Message(
            "用法: skills-manager library-compare <来源> [--select <路径>]... [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let outcome = crate::library_import::compare_import(
        &locations,
        &source,
        (!selected.is_empty()).then_some(selected.as_slice()),
    )?;
    if json {
        print_json(&outcome)?;
        return Ok(());
    }
    if outcome.items.is_empty() {
        println!("没有发现同名技能。");
    }
    for item in &outcome.items {
        println!("{} → 同名 Skill {}", item.path, item.existing_skill);
        println!("  候选来源 {}", item.location);
        if let Some(identical) = &item.identical {
            println!(
                "  内容已与变体 {} 的 {} {} 相同",
                identical.variant, identical.version, identical.revision
            );
        }
        for comparison in &item.comparisons {
            println!(
                "  变体 {} 最新 {} {}（{}）：新增 {} 个、删除 {} 个、修改 {} 个文件",
                comparison.variant,
                comparison.version,
                comparison.revision,
                comparison.imported_at,
                comparison.added.len(),
                comparison.removed.len(),
                comparison.modified.len()
            );
            for origin in &comparison.origins {
                println!(
                    "    已有来源 {}",
                    library_origin_text(std::slice::from_ref(origin))
                );
            }
            for path in &comparison.added {
                println!("    新增 {path}");
            }
            for path in &comparison.removed {
                println!("    删除 {path}");
            }
            for modified in &comparison.modified {
                println!("    修改 {}（{}）", modified.path, modified.summary);
                if let Some(line_diff) = &modified.line_diff {
                    for line in line_diff.lines() {
                        println!("      {line}");
                    }
                }
            }
        }
        println!("  可用 --decide {}=<history|variant|separate>", item.path);
    }
    Ok(())
}

/// 只读扫描各 Harness 中尚未管理的技能。
pub fn harness_scan(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("harness-scan"));
    let json = args.iter().any(|arg| arg == "--json");
    for arg in args {
        if arg != "--json" {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let scan = crate::harness_takeover::scan_harness(&locations)?;
    if json {
        print_json(&scan)?;
        return Ok(());
    }
    println!("Harness：");
    for harness in &scan.harnesses {
        let abnormal = harness
            .message
            .as_ref()
            .map(|message| format!("  异常：{message}"))
            .unwrap_or_default();
        println!(
            "  {}  {}  未管理 {} 个，已管理 {} 个{}",
            harness.name, harness.skills_path, harness.unmanaged, harness.managed, abnormal
        );
    }
    println!("未被管理的技能（共 {} 个）：", scan.skills.len());
    for skill in &scan.skills {
        let description = skill.description.as_deref().unwrap_or("-");
        println!("[ ] {}  {}  {}", skill.id, skill.name, description);
        println!(
            "  所在 Harness：{}",
            skill
                .harnesses
                .iter()
                .map(|harness| harness.name.as_str())
                .collect::<Vec<_>>()
                .join("、")
        );
        for copy in &skill.copies {
            let link = copy
                .link
                .as_ref()
                .map(|link| format!("（链接 → {link}）"))
                .unwrap_or_default();
            let pending = if copy.status == "pendingConfirmation" {
                "（已接管，待在分发预览中确认登记）"
            } else {
                ""
            };
            println!("  位置 {}{}{}", copy.path, link, pending);
        }
        print_dependency_hint(&skill.dependencies);
        if let Some(in_library) = &skill.in_library {
            println!(
                "  资源库已有相同内容：{} / {} / {}",
                in_library.skill, in_library.variant, in_library.version
            );
        }
        if let Some(existing) = &skill.existing_skill {
            if skill.in_library.is_none() {
                let first = skill
                    .copies
                    .first()
                    .map(|copy| copy.path.as_str())
                    .unwrap_or_default();
                println!(
                    "  资源库已有同名 Skill「{}」，需确认：library-compare {} 查看差异，harness-takeover 加 --decide",
                    existing, first
                );
            }
        }
    }
    for warning in &scan.warnings {
        println!("! {warning}");
    }
    println!("提示：harness-takeover --select <id>");
    Ok(())
}

/// 接管勾选的 Harness 技能入库；绝不改写 Harness 原件。
pub fn harness_takeover(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("harness-takeover"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut selected = Vec::new();
    let mut decisions = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--select" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --select 的值".into()));
                };
                selected.push(value.clone());
            }
            "--decide" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --decide 的值".into()));
                };
                decisions.push(crate::library_import::parse_decision(value)?);
            }
            value => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
        }
        index += 1;
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::Takeover {
            selected,
            decisions,
        },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
    } else {
        for item in &outcome.imported {
            println!(
                "已接管 {} → Skill {} 修订 {}（Harness 原件未改动，待在分发预览中确认登记）",
                item.id, item.skill, item.revision
            );
        }
        for item in &outcome.pending {
            println!("待确认 {} → 同名 Skill {}", item.id, item.existing_skill);
        }
    }
    if !outcome.pending.is_empty() {
        let items = outcome
            .pending
            .iter()
            .map(|item| format!("{}（library-compare {}）", item.id, item.compare_source))
            .collect::<Vec<_>>()
            .join("、");
        return Err(AppError::Message(format!(
            "同名 Skill 待确认：{items}；不会自动合并同名技能。请用 harness-takeover --decide <id>=<history|variant|separate> 确认"
        )));
    }
    Ok(())
}

/// 统一导入入口：重新扫描来源，只把显式勾选的路径入库。
pub fn library_import(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-import"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut source: Option<String> = None;
    let mut selected = Vec::new();
    let mut decisions = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--select" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --select 的值".into()));
                };
                selected.push(value.clone());
            }
            "--decide" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --decide 的值".into()));
                };
                decisions.push(crate::library_import::parse_decision(value)?);
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if source.is_some() {
                    return Err(AppError::Message(format!("多余的来源参数：{value}")));
                }
                source = Some(value.to_string());
            }
        }
        index += 1;
    }
    let Some(source) = source else {
        return Err(AppError::Message(
            "用法: skills-manager library-import <来源> --select <路径> [--select <路径>]... [--json]"
                .into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let op = crate::maintenance::LibraryImport {
        source,
        selected,
        decisions,
    };
    run_library_import(&crate::change_gate::Ctx::new(&locations, None), &op, json).map(|_| ())
}

/// 提交入库并打印结果；只给出预览时返回 `false`。
fn run_library_import(
    ctx: &crate::change_gate::Ctx,
    op: &crate::maintenance::LibraryImport,
    json: bool,
) -> AppResult<bool> {
    let Some(outcome) = submit_with(ctx, op, json, || Ok(()))? else {
        return Ok(false);
    };
    if json {
        print_json(&outcome)?;
    }
    let crate::maintenance::Classified {
        outcome,
        classification,
    } = outcome;
    if !json {
        for item in &outcome.imported {
            println!(
                "已导入 {} → Skill {} 修订 {}",
                item.path, item.outcome.skill, item.outcome.revision
            );
        }
        for item in &outcome.pending {
            println!("待确认 {} → 同名 Skill {}", item.path, item.existing_skill);
        }
        if let Some(report) = &classification {
            for result in &report.results {
                let single = crate::library_ai_classify::AutoClassificationReport {
                    results: vec![result.clone()],
                };
                if let Some(summary) = crate::library_ai_classify::human_summary(&single) {
                    println!("{summary}");
                }
            }
        }
    }
    if !outcome.pending.is_empty() {
        let paths = outcome
            .pending
            .iter()
            .map(|item| item.path.as_str())
            .collect::<Vec<_>>()
            .join("、");
        return Err(AppError::Message(format!(
            "同名 Skill 待确认：{paths}；不会自动合并同名技能。请用 library-compare 查看差异，并用 library-import --decide <路径>=<history|variant|separate> 确认"
        )));
    }
    Ok(true)
}

fn print_delete_impact(category: &str, impact: &serde_json::Value) {
    println!("分类「{category}」仍被使用或关联：");
    let skills = impact["skills"].as_array().cloned().unwrap_or_default();
    if skills.is_empty() {
        println!("  没有 Skill 使用该分类");
    }
    for skill in &skills {
        let locked = if skill["locked"].as_bool().unwrap_or(false) {
            "（锁定）"
        } else {
            ""
        };
        println!("  Skill {}{}", skill["name"].as_str().unwrap_or(""), locked);
    }
    let harnesses = impact["linkedHarnesses"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for harness in &harnesses {
        println!("  关联 Harness {}", harness.as_str().unwrap_or(""));
    }
    let becomes = impact["becomesUncategorized"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if !becomes.is_empty() {
        let names: Vec<&str> = becomes.iter().filter_map(|item| item.as_str()).collect();
        println!("  删除后变为待分类：{}", names.join("、"));
    }
    println!("删除分类只移除分类关联，Skill 本身不会被删除。");
}

/// 分类清单：只读列出有效分类与计数。
pub fn library_categories(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-categories"));
    let json = args.iter().any(|arg| arg == "--json");
    for arg in args {
        if arg != "--json" {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let listing = crate::library_categories::list_categories(&locations)?;
    if json {
        print_json(&listing)?;
        return Ok(());
    }
    println!("分类（共 {} 个）：", listing.categories.len());
    for category in &listing.categories {
        println!(
            "  {}  {} 个 Skill（{} 个锁定）",
            category.name, category.skill_count, category.locked_skill_count
        );
    }
    println!(
        "待分类 Skill：{} 个；资源库共 {} 个 Skill",
        listing.uncategorized_count, listing.skill_count
    );
    Ok(())
}

fn single_name_arg(args: &[String], usage: &str) -> AppResult<(String, bool)> {
    let json = args.iter().any(|arg| arg == "--json");
    let mut name: Option<String> = None;
    for arg in args {
        if arg == "--json" {
            continue;
        }
        if arg.starts_with('-') {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
        if name.is_some() {
            return Err(AppError::Message(format!("多余的名称参数：{arg}")));
        }
        name = Some(arg.clone());
    }
    let Some(name) = name else {
        return Err(AppError::Message(usage.to_string()));
    };
    Ok((name, json))
}

/// 新增分类：重名拒绝且零写入。
pub fn library_category_add(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-category-add"));
    let (name, json) = single_name_arg(
        args,
        "用法: skills-manager library-category-add <名称> [--json]",
    )?;
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::CategoryAdd { name },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
    } else {
        println!(
            "已添加分类「{}」",
            outcome["category"].as_str().unwrap_or("")
        );
    }
    Ok(())
}

/// 重命名分类：各 Skill 条目同步改名，锁定状态不变。
pub fn library_category_rename(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-category-rename"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut names = Vec::new();
    for arg in args {
        if arg == "--json" {
            continue;
        }
        if arg.starts_with('-') {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
        names.push(arg.clone());
    }
    if names.len() != 2 {
        return Err(AppError::Message(
            "用法: skills-manager library-category-rename <旧名称> <新名称> [--json]".into(),
        ));
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::CategoryRename {
            from: names[0].clone(),
            to: names[1].clone(),
        },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
    } else {
        let skills: Vec<&str> = outcome["skills"]
            .as_array()
            .map(|list| list.iter().filter_map(|item| item.as_str()).collect())
            .unwrap_or_default();
        println!(
            "已将分类「{}」重命名为「{}」",
            outcome["from"].as_str().unwrap_or(""),
            outcome["to"].as_str().unwrap_or("")
        );
        if !skills.is_empty() {
            println!("影响 {} 个 Skill：{}", skills.len(), skills.join("、"));
        }
    }
    Ok(())
}

/// 删除分类：仍被使用或有关联 Harness 时需 --yes 确认；Skill 本身不会被删除。
pub fn library_category_delete(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-category-delete"));
    let json = args.iter().any(|arg| arg == "--json");
    let yes = args.iter().any(|arg| arg == "--yes");
    let mut name: Option<String> = None;
    for arg in args {
        if arg == "--json" || arg == "--yes" {
            continue;
        }
        if arg.starts_with('-') {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
        if name.is_some() {
            return Err(AppError::Message(format!("多余的名称参数：{arg}")));
        }
        name = Some(arg.clone());
    }
    let Some(name) = name else {
        return Err(AppError::Message(
            "用法: skills-manager library-category-delete <名称> [--yes] [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::CategoryDelete {
            name,
            confirmed: yes,
        },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
        return Ok(());
    }
    let category = outcome["category"].as_str().unwrap_or("");
    if outcome["status"] == "confirmationRequired" {
        print_delete_impact(category, &outcome["impact"]);
        println!("未删除：确认删除请加 --yes。");
    } else {
        println!("已删除分类「{category}」；Skill 本身不会被删除。");
    }
    Ok(())
}

/// 手动设置分类：非空即锁定；--none 清空为待分类且不锁定。
pub fn library_delete(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-delete"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut skill: Option<String> = None;
    let mut variant: Option<String> = None;
    let mut version: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--variant" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --variant 的值".into()));
                };
                variant = Some(value.clone());
            }
            "--version" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --version 的值".into()));
                };
                version = Some(value.clone());
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if skill.is_some() {
                    return Err(AppError::Message(format!("多余的 Skill 参数：{value}")));
                }
                skill = Some(value.to_string());
            }
        }
        index += 1;
    }
    let Some(skill) = skill else {
        return Err(AppError::Message(
            "用法: skills-manager library-delete <Skill> [--variant <变体> [--version <版本>]] [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    if let Some(variant) = variant {
        let Some(version) = version else {
            let op = crate::maintenance::DeleteVariant { skill, variant };
            let Some(outcome) = submit(&locations, &op, json)? else {
                return Ok(());
            };
            if json {
                print_json(&outcome)?;
            } else {
                println!(
                    "已将 {} / {} 变体移入回收站（修订 {} 个；未改动任何 Harness 安装）",
                    outcome.skill,
                    outcome.variant,
                    outcome.revisions.len()
                );
            }
            return Ok(());
        };
        let op = crate::maintenance::DeleteVersion {
            skill,
            variant,
            version,
        };
        let Some(outcome) = submit(&locations, &op, json)? else {
            return Ok(());
        };
        if json {
            print_json(&outcome)?;
        } else {
            println!(
                "已将 {} / {} / {} 移入回收站（修订 {} 个；未改动任何 Harness 安装）",
                outcome.skill,
                outcome.variant,
                outcome.version,
                outcome.revisions.len()
            );
        }
        return Ok(());
    }
    if version.is_some() {
        return Err(AppError::Message("--version 需要同时提供 --variant".into()));
    }
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::DeleteSkill { skill },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
    } else {
        println!(
            "已从资源库删除 Skill {}（修订 {} 个；未改动任何 Harness 安装，修订内容保留在本机）",
            outcome.skill,
            outcome.revisions.len()
        );
    }
    Ok(())
}

/// 设备只读列表（DESIGN §6，离线读缓存）。
pub fn library_devices(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-devices"));
    let json = args.iter().any(|arg| arg == "--json");
    for arg in args {
        if arg != "--json" {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let view = crate::library_usage::devices_view(&locations)?;
    if json {
        print_json(&view)?;
    } else {
        let empty = Vec::new();
        let devices = view["devices"].as_array().unwrap_or(&empty);
        println!("设备（共 {} 台）：", devices.len());
        for device in devices {
            println!(
                "  {}{}",
                device["label"].as_str().unwrap_or_default(),
                if device["thisDevice"] == serde_json::json!(true) {
                    "（本机）"
                } else {
                    ""
                }
            );
        }
    }
    Ok(())
}

/// 退役设备。
pub fn library_device_retire(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-device-retire"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut id: Option<String> = None;
    for arg in args {
        match arg.as_str() {
            "--json" => {}
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if id.is_some() {
                    return Err(AppError::Message(format!("多余的设备参数：{value}")));
                }
                id = Some(value.to_string());
            }
        }
    }
    let Some(id) = id else {
        return Err(AppError::Message(
            "用法: skills-manager library-device-retire <设备ID或唯一前缀> [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::DeviceRetire { id },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
    } else {
        println!(
            "已退役设备 {}。",
            outcome["deviceId"].as_str().unwrap_or_default()
        );
    }
    Ok(())
}

/// 回收站只读列表。
pub fn library_trash(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-trash"));
    let json = args.iter().any(|arg| arg == "--json");
    for arg in args {
        if arg != "--json" {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let view = crate::library_trash::list_trash(&locations)?;
    if json {
        print_json(&view)?;
    } else {
        let empty = Vec::new();
        let items = view["items"].as_array().unwrap_or(&empty);
        println!("回收站（共 {} 项）：", items.len());
        for item in items {
            println!(
                "  {}（{}，删除于 {}）",
                item["id"].as_str().unwrap_or_default(),
                item["kind"].as_str().unwrap_or_default(),
                item["deletedAt"].as_str().unwrap_or_default()
            );
        }
    }
    Ok(())
}

/// 清理预览或按编号确认。
pub fn library_purge(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-purge"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut preview_id: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--preview-id" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --preview-id 的值".into()));
                };
                preview_id = Some(value.clone());
            }
            value => return Err(AppError::Message(format!("未知参数：{value}"))),
        }
        index += 1;
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let op = crate::maintenance::Purge { preview_id };
    let ctx = crate::change_gate::Ctx::new(&locations, None);
    let show = || {
        let preview = crate::library_trash::preview_purge(&locations)?;
        println!(
            "清理预览：{}",
            preview["previewId"].as_str().unwrap_or_default()
        );
        Ok(())
    };
    let Some(outcome) = submit_with(&ctx, &op, json, show)? else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
    } else {
        println!("清理完成。");
    }
    Ok(())
}

/// 按回收站 id 恢复（显式 id 即确认）。
pub fn library_state_history(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-state-history"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut skill: Option<String> = None;
    let mut mcp: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--skill" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --skill 的值".into()));
                };
                skill = Some(value.clone());
            }
            "--mcp" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --mcp 的值".into()));
                };
                mcp = Some(value.clone());
            }
            value => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
        }
        index += 1;
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let view = crate::library_history::state_history(&locations, skill.as_deref(), mcp.as_deref())?;
    if json {
        print_json(&view)?;
    } else {
        let empty = Vec::new();
        let entries = view["entries"].as_array().unwrap_or(&empty);
        println!("{} 的状态历史（共 {} 条）：", view["display"].as_str().unwrap_or(""), entries.len());
        for entry in entries {
            let marker = if entry["current"] == true { "（当前）" } else { "" };
            println!("  {} {}{}", entry["id"].as_str().unwrap_or(""), entry["at"].as_str().unwrap_or(""), marker);
        }
    }
    Ok(())
}

pub fn library_state_restore(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-state-restore"));
    let json = args.iter().any(|arg| arg == "--json");
    let positional: Vec<&String> = args.iter().filter(|arg| !arg.starts_with('-')).collect();
    let [entry_id] = positional.as_slice() else {
        return Err(AppError::Message(
            "用法: skills-manager library-state-restore <条目id> [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::StateRestore {
            id: entry_id.to_string(),
        },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
    } else if outcome["changed"] == true {
        println!("已恢复到历史状态");
    } else {
        println!("当前状态与历史条目一致，未变化");
    }
    Ok(())
}

pub fn library_trash_restore(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-trash-restore"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut id: Option<String> = None;
    for arg in args {
        match arg.as_str() {
            "--json" => {}
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if id.is_some() {
                    return Err(AppError::Message(format!("多余的 id 参数：{value}")));
                }
                id = Some(value.to_string());
            }
        }
    }
    let Some(id) = id else {
        return Err(AppError::Message(
            "用法: skills-manager library-trash-restore <id> [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::TrashRestore { id: id.clone() },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
    } else {
        println!("已恢复回收站项 {id}。");
    }
    Ok(())
}

pub fn library_category_set(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-category-set"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut skill: Option<String> = None;
    let mut categories = Vec::new();
    let mut none = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--none" => none = true,
            "--category" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --category 的值".into()));
                };
                categories.push(value.clone());
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if skill.is_some() {
                    return Err(AppError::Message(format!("多余的 Skill 参数：{value}")));
                }
                skill = Some(value.to_string());
            }
        }
        index += 1;
    }
    let Some(skill) = skill else {
        return Err(AppError::Message(
            "用法: skills-manager library-category-set <Skill> (--category <分类>... | --none) [--json]"
                .into(),
        ));
    };
    if none == !categories.is_empty() {
        return Err(AppError::Message("--category 与 --none 只能二选一".into()));
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::CategorySet { skill, categories },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
        return Ok(());
    }
    let names: Vec<&str> = outcome["categories"]
        .as_array()
        .map(|list| list.iter().filter_map(|item| item.as_str()).collect())
        .unwrap_or_default();
    let skill_name = outcome["skill"].as_str().unwrap_or("");
    if outcome["status"] == "unchanged" {
        println!("Skill「{skill_name}」的分类未变化");
    } else if names.is_empty() {
        println!("已清空 Skill「{skill_name}」的分类（待分类，不锁定）");
    } else {
        println!(
            "已设置 Skill「{skill_name}」的分类：{}（已锁定）",
            names.join("、")
        );
    }
    Ok(())
}

/// 解锁分类：分类保留，自动分类可再次覆盖。
pub fn library_category_unlock(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-category-unlock"));
    let (name, json) = single_name_arg(
        args,
        "用法: skills-manager library-category-unlock <Skill> [--json]",
    )?;
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::CategoryUnlock { skill: name },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
        return Ok(());
    }
    let skill_name = outcome["skill"].as_str().unwrap_or("");
    if outcome["status"] == "unchanged" {
        println!("Skill「{skill_name}」的分类本就未锁定，未变化");
    } else {
        println!("已解锁 Skill「{skill_name}」的分类（分类保留）");
    }
    Ok(())
}

fn sweep_before_draft_command(
    locations: &crate::legacy_migration::LegacyLocations,
    emit_stderr: bool,
) -> crate::library_drafts::SweepReport {
    match crate::library_drafts::sweep_drafts(locations, crate::library_drafts::draft_now()) {
        Ok(report) => {
            if emit_stderr {
                for notice in &report.notices {
                    eprintln!("提示：{}", notice.message);
                }
                for cleaned in &report.cleaned {
                    eprintln!("已清理过期草稿 {}（{}）", cleaned.id, cleaned.name);
                }
            }
            report
        }
        Err(error) => {
            eprintln!("警告：草稿过期清理失败：{error}");
            crate::library_drafts::SweepReport::default()
        }
    }
}

/// 列出草稿，并执行过期提醒与清理。
pub fn draft_list(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("draft-list"));
    let json = args.iter().any(|arg| arg == "--json");
    for value in args {
        if value != "--json" {
            return Err(AppError::Message(format!("未知参数：{value}")));
        }
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let sweep = sweep_before_draft_command(&locations, false);
    let outcome =
        crate::library_drafts::list_drafts(&locations, crate::library_drafts::draft_now(), sweep)?;
    if json {
        print_json(&outcome)?;
    } else {
        for draft in &outcome.drafts {
            println!(
                "草稿 {}（{}）：{}，过期时间 {}",
                draft.id, draft.name, draft.path, draft.expires_at
            );
        }
        for notice in &outcome.notices {
            println!("提示：{}", notice.message);
        }
        for cleaned in &outcome.cleaned {
            println!("已清理过期草稿 {}（{}）", cleaned.id, cleaned.name);
        }
    }
    Ok(())
}

/// 显示一个草稿的文件、验证状态与入库阻塞原因。
pub fn draft_show(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("draft-show"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut id: Option<String> = None;
    for value in args {
        match value.as_str() {
            "--json" => {}
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if id.is_some() {
                    return Err(AppError::Message(format!("多余的草稿参数：{value}")));
                }
                id = Some(value.to_string());
            }
        }
    }
    let Some(id) = id else {
        return Err(AppError::Message(
            "用法: skills-manager draft-show <id> [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    sweep_before_draft_command(&locations, true);
    let outcome =
        crate::library_drafts::show_draft(&locations, &id, crate::library_drafts::draft_now())?;
    if json {
        print_json(&outcome)?;
        return Ok(());
    }
    println!("草稿 {}（{}）：{}", outcome.id, outcome.name, outcome.path);
    println!("文件：{} 个", outcome.files.len());
    for verification in &outcome.verifications {
        let record = &verification.record;
        let method = match record.method.as_str() {
            "automatic" => "自动",
            "manual" => "人工",
            other => other,
        };
        println!(
            "验证 {}（{}）：{}（{}）{}",
            record.target,
            record.target_name,
            verification_status_text(&record.status),
            method,
            if verification.stale {
                "［内容已变化，需重新验证］"
            } else {
                ""
            }
        );
    }
    if outcome.promotable {
        println!("可以入库");
    } else {
        println!("不能入库：");
        for blocker in &outcome.blockers {
            println!("  - {blocker}");
        }
    }
    Ok(())
}

/// 将外部文件夹导入为可编辑草稿。
pub fn draft_import(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("draft-import"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut folder: Option<String> = None;
    for value in args {
        match value.as_str() {
            "--json" => {}
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if folder.is_some() {
                    return Err(AppError::Message(format!("多余的文件夹参数：{value}")));
                }
                folder = Some(value.to_string());
            }
        }
    }
    let Some(folder) = folder else {
        return Err(AppError::Message(
            "用法: skills-manager draft-import <文件夹> [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    sweep_before_draft_command(&locations, true);
    let outcome = crate::library_drafts::import_folder(&locations, std::path::Path::new(&folder))?;
    if json {
        print_json(&outcome)?;
    } else {
        println!("已创建草稿 {}：{}", outcome.id, outcome.path);
    }
    Ok(())
}

/// 从资源库修订创建可编辑草稿。
pub fn draft_create(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("draft-create"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut revision: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--from" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --from 的修订".into()));
                };
                revision = Some(value.clone());
            }
            value => return Err(AppError::Message(format!("未知参数：{value}"))),
        }
        index += 1;
    }
    let Some(revision) = revision else {
        return Err(AppError::Message(
            "用法: skills-manager draft-create --from <修订> [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    sweep_before_draft_command(&locations, true);
    let outcome = crate::library_drafts::create_from_revision(&locations, &revision)?;
    if json {
        print_json(&outcome)?;
    } else {
        println!("已创建草稿 {}：{}", outcome.id, outcome.path);
    }
    Ok(())
}

/// 验证草稿当前内容在指定目标中的隔离加载结果。
pub fn draft_verify(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("draft-verify"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut id: Option<String> = None;
    let mut target: Option<String> = None;
    let mut manual: Option<String> = None;
    let mut note: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--target" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --target 的值".into()));
                };
                target = Some(value.clone());
            }
            "--manual" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --manual 的值".into()));
                };
                manual = Some(value.clone());
            }
            "--note" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --note 的值".into()));
                };
                note = Some(value.clone());
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if id.is_some() {
                    return Err(AppError::Message(format!("多余的草稿参数：{value}")));
                }
                id = Some(value.to_string());
            }
        }
        index += 1;
    }
    let (Some(id), Some(target)) = (id, target) else {
        return Err(AppError::Message(
            "用法: skills-manager draft-verify <id> --target <目标> [--manual passed|failed] [--note <说明>] [--json]".into(),
        ));
    };
    if note.is_some() && manual.is_none() {
        return Err(AppError::Message("--note 只能配合 --manual 使用".into()));
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    sweep_before_draft_command(&locations, true);
    let outcome = crate::library_drafts::verify_draft(
        &locations,
        &id,
        &target,
        manual.map(|result| crate::variant_verification::ManualVerdict { result, note }),
    )?;
    if json {
        print_json(&outcome)?;
        return Ok(());
    }
    let record = &outcome.record;
    println!(
        "验证草稿 {} × {}（{}）：{}",
        id,
        record.target_name,
        record.target,
        verification_status_text(&record.status)
    );
    if let Some(steps) = &outcome.steps {
        println!("人工验收步骤：");
        for (index, step) in steps.iter().enumerate() {
            println!("  {}. {step}", index + 1);
        }
    } else if !outcome.recorded {
        println!("已有确定结果，未覆盖");
    }
    Ok(())
}

/// 将通过验证的草稿入库。
pub fn draft_promote(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("draft-promote"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut id: Option<String> = None;
    let mut skill: Option<String> = None;
    let mut variant: Option<String> = None;
    let mut targets = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--skill" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --skill 的值".into()));
                };
                skill = Some(value.clone());
            }
            "--variant" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --variant 的值".into()));
                };
                variant = Some(value.clone());
            }
            "--target" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --target 的值".into()));
                };
                targets.push(value.clone());
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if id.is_some() {
                    return Err(AppError::Message(format!("多余的草稿参数：{value}")));
                }
                id = Some(value.to_string());
            }
        }
        index += 1;
    }
    let Some(id) = id else {
        return Err(AppError::Message(
            "用法: skills-manager draft-promote <id> [--skill <已有 Skill 名>] [--variant <名>] [--target <目标>]... [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    sweep_before_draft_command(&locations, true);
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::DraftPromote {
            id: id.clone(),
            skill,
            variant,
            targets,
        },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
    } else {
        let crate::maintenance::Classified {
            outcome,
            classification,
        } = outcome;
        println!(
            "草稿 {id} 已入库为 {} / {} / 修订 {}",
            outcome.skill, outcome.variant, outcome.revision
        );
        if let Some(report) = &classification {
            if let Some(summary) = crate::library_ai_classify::human_summary(report) {
                println!("{summary}");
            }
        }
    }
    Ok(())
}

/// 显示或保存新版 S3 同步配置；访问密钥与口令只从指定环境变量读取。
pub fn library_sync_config(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-sync-config"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut options = crate::library_sync::SyncConfigOptions::default();
    let mut index = 0;
    while index < args.len() {
        let value = |name: &str, index: &mut usize| -> AppResult<String> {
            *index += 1;
            args.get(*index)
                .cloned()
                .ok_or_else(|| AppError::Message(format!("缺少 {name} 的值")))
        };
        match args[index].as_str() {
            "--json" => {}
            "--endpoint" => options.endpoint = Some(value("--endpoint", &mut index)?),
            "--bucket" => options.bucket = Some(value("--bucket", &mut index)?),
            "--region" => options.region = Some(value("--region", &mut index)?),
            "--access-key-id-env" => {
                options.access_key_id_env = Some(value("--access-key-id-env", &mut index)?)
            }
            "--secret-access-key-env" => {
                options.secret_access_key_env = Some(value("--secret-access-key-env", &mut index)?)
            }
            "--encrypt" => {
                let value = value("--encrypt", &mut index)?;
                options.encrypt = Some(match value.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => {
                        return Err(AppError::Message(
                            "--encrypt 只接受 on 或 off，未做任何改动".into(),
                        ))
                    }
                });
            }
            "--password-env" => {
                options.password_env = Some(value("--password-env", &mut index)?)
            }
            "--clear-password" => options.clear_password = true,
            "--interval" => {
                let value = value("--interval", &mut index)?;
                options.interval_minutes = Some(if value == "off" {
                    0
                } else {
                    match value.parse::<u32>() {
                        Ok(minutes) if (1..=1440).contains(&minutes) => minutes,
                        _ => {
                            return Err(AppError::Message(
                                "--interval 只接受 1 到 1440 的分钟数或 off，未做任何改动".into(),
                            ))
                        }
                    }
                });
            }
            other => return Err(AppError::Message(format!("未知参数：{other}"))),
        }
        index += 1;
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(view) = submit(
        &locations,
        &crate::maintenance::SyncConfig { options },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&view)?;
    } else {
        println!(
            "新版同步：endpoint {} / bucket {} / region {} / 加密 {} / 前缀 {}",
            view.endpoint.as_deref().unwrap_or("（未配置）"),
            view.bucket.as_deref().unwrap_or("（未配置）"),
            view.region,
            if view.encrypt { "开" } else { "关" },
            view.prefix
        );
        println!(
            "凭据：访问密钥{} / 私有访问密钥{} / 口令{}",
            if view.has_access_key_id { "已保存" } else { "未保存" },
            if view.has_secret_access_key { "已保存" } else { "未保存" },
            if view.has_password { "已保存" } else { "未保存" }
        );
    }
    Ok(())
}

/// 测试新版同步地址、凭据与桶权限。
pub fn library_sync_test(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-sync-test"));
    let json = args.iter().any(|arg| arg == "--json");
    for arg in args {
        if arg != "--json" {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let report = crate::library_sync::test_connection(&locations, None)?;
    if json {
        print_json(&report)?;
    } else {
        let label = |status: &str| match status {
            "ok" => "正常",
            "failed" => "失败",
            _ => "跳过",
        };
        for (name, check) in [
            ("地址", &report.checks.address),
            ("凭据", &report.checks.credentials),
            ("桶", &report.checks.bucket),
        ] {
            println!("{}：{} — {}", name, label(&check.status), check.message);
        }
    }
    if !report.ok {
        return Err(AppError::Message("新版同步连接测试未通过".to_string()));
    }
    Ok(())
}

/// 手动执行一次新版资源库同步（先拉后推）。
pub fn library_sync(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-sync"));
    let json = args.iter().any(|arg| arg == "--json");
    for arg in args {
        if arg != "--json" {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let report = crate::library_sync::run_library_sync(&locations)?;
    if json {
        print_json(&report)?;
    } else {
        println!(
            "新版同步{}：上传 {} 项，下载 {} 项，拦截 {} 项，排除 {} 项，跳过 {} 项",
            if report.status == "ok" { "完成" } else { "需要确认" },
            report.uploaded.len(),
            report.downloaded.len(),
            report.blocked.len(),
            report.excluded.len(),
            report.skipped.len()
        );
    }
    Ok(())
}

/// 查看新版同步状态与待确认敏感内容；离线计算，不连接远端。
pub fn library_sync_status(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-sync-status"));
    let json = args.iter().any(|arg| arg == "--json");
    for arg in args {
        if arg != "--json" {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let view = crate::library_sync::library_sync_status(&locations)?;
    if json {
        print_json(&view)?;
    } else {
        println!(
            "新版同步状态：配置{} / 待确认 {} 项 / 已排除 {} 项 / 决定 {} 项 / 待补传 {} 项",
            if view.configured { "已完成" } else { "未完成" },
            view.pending_review.len(),
            view.excluded_revisions.len(),
            view.decisions.len(),
            view.pending_upload_count
        );
        if !view.same_name_conflicts.is_empty() {
            println!(
                "同名冲突待处理 {} 项（处理方式见后续双端冲突处理）",
                view.same_name_conflicts.len()
            );
            for conflict in &view.same_name_conflicts {
                let revisions = conflict
                    .revisions
                    .iter()
                    .map(|revision| revision.revision.as_str())
                    .collect::<Vec<_>>()
                    .join("、");
                println!(
                    "  {}：来自设备 {}，修订 {}",
                    conflict.skill, conflict.device_id, revisions
                );
            }
        }
        if !view.metadata_conflicts.is_empty() {
            println!(
                "元数据冲突待处理 {} 项（处理方式见后续双端冲突处理）",
                view.metadata_conflicts.len()
            );
            for conflict in &view.metadata_conflicts {
                println!("  {}：{}", conflict.kind, conflict.key);
            }
        }
    }
    Ok(())
}

/// 记录一个疑似敏感修订的用户决定。
pub fn library_sync_decide(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-sync-decide"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut revision: Option<String> = None;
    let mut mcp: Option<String> = None;
    let mut exclude = false;
    let mut not_sensitive = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--exclude" => exclude = true,
            "--not-sensitive" => not_sensitive = true,
            "--mcp" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("--mcp 需要服务名".into()));
                };
                mcp = Some(value.clone());
            }
            value if revision.is_none() && !value.starts_with('-') => {
                revision = Some(value.to_string())
            }
            other => return Err(AppError::Message(format!("未知参数：{other}"))),
        }
        index += 1;
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    if let Some(server) = mcp {
        if exclude {
            return Err(AppError::Message(
                "MCP 服务只支持 --not-sensitive，不支持 --exclude".into(),
            ));
        }
        if !not_sensitive {
            return Err(AppError::Message(
                "用法: skills-manager library-sync-decide --mcp <服务> --not-sensitive [--json]"
                    .into(),
            ));
        }
        if revision.is_some() {
            return Err(AppError::Message("--mcp 与修订参数互斥".into()));
        }
        let op = crate::maintenance::SyncDecideMcp { server };
        let Some(decision) = submit(&locations, &op, json)? else {
            return Ok(());
        };
        if json {
            print_json(&decision)?;
        } else {
            println!(
                "已记录新版同步决定：MCP {} → {}",
                decision.server, decision.decision
            );
        }
        return Ok(());
    }
    let Some(revision) = revision else {
        return Err(AppError::Message(
            "用法: skills-manager library-sync-decide <修订> (--exclude | --not-sensitive) [--json]"
                .into(),
        ));
    };
    let Some(decision) = submit(
        &locations,
        &crate::maintenance::SyncDecide {
            revision,
            exclude,
            not_sensitive,
        },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&decision)?;
    } else {
        println!(
            "已记录新版同步决定：{} → {}",
            decision.revision, decision.decision
        );
    }
    Ok(())
}

/// 列出同步冲突；离线计算，不连接远端。
pub fn library_sync_conflicts(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-sync-conflicts"));
    let json = args.iter().any(|arg| arg == "--json");
    for arg in args {
        if arg != "--json" {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let list = crate::library_sync_conflicts::list_conflicts(&locations)?;
    if json {
        print_json(&list)?;
    } else {
        println!("同步冲突 {} 项", list.conflict_count);
        for conflict in &list.conflicts {
            let remote_devices = conflict
                .remote
                .iter()
                .map(|side| side.device.as_str())
                .collect::<Vec<_>>()
                .join("、");
            println!(
                "  {}（{}）：本机 {} vs 远端 {}",
                conflict.id, conflict.kind, conflict.local.device, remote_devices
            );
        }
    }
    Ok(())
}

/// 查看单个同步冲突详情；离线计算，不连接远端。
pub fn library_sync_conflict(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-sync-conflict"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut id: Option<String> = None;
    for arg in args {
        match arg.as_str() {
            "--json" => {}
            value if id.is_none() && !value.starts_with('-') => id = Some(value.to_string()),
            other => return Err(AppError::Message(format!("未知参数：{other}"))),
        }
    }
    let Some(id) = id else {
        return Err(AppError::Message(
            "用法: skills-manager library-sync-conflict <id> [--json]".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let view = crate::library_sync_conflicts::conflict_detail(&locations, &id)?;
    if json {
        print_json(&view)?;
    } else {
        println!(
            "冲突 {}（{}，{}）：本机 {} vs 远端 {}，可选项 {}",
            view.id,
            view.category,
            view.kind,
            view.local.device,
            view.remote
                .iter()
                .map(|side| side.device.as_str())
                .collect::<Vec<_>>()
                .join("、"),
            view.resolutions.join(" / ")
        );
    }
    Ok(())
}

/// 解决一个同步冲突：离线可用；选项与类别不符时整条拒绝、零写入。
pub fn library_sync_resolve(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-sync-resolve"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut positionals: Vec<String> = Vec::new();
    let mut local = false;
    let mut remote = false;
    let mut keep = false;
    let mut delete = false;
    let mut decide = false;
    for arg in args {
        match arg.as_str() {
            "--json" => {}
            "--local" => local = true,
            "--remote" => remote = true,
            "--keep" => keep = true,
            "--delete" => delete = true,
            "--decide" => decide = true,
            value if !value.starts_with('-') => positionals.push(value.to_string()),
            other => return Err(AppError::Message(format!("未知参数：{other}"))),
        }
    }
    let usage = "用法: skills-manager library-sync-resolve <id> (--local | --remote [<设备>] | --keep | --delete | --decide <选择>) [--json]";
    let option_count = [local, remote, keep, delete, decide]
        .iter()
        .filter(|flag| **flag)
        .count();
    if option_count != 1 || positionals.is_empty() {
        return Err(AppError::Message(usage.into()));
    }
    let id = positionals[0].clone();
    let resolution = if local {
        crate::library_sync_conflicts::ConflictResolution::Local
    } else if remote {
        crate::library_sync_conflicts::ConflictResolution::Remote(positionals.get(1).cloned())
    } else if keep {
        crate::library_sync_conflicts::ConflictResolution::Keep
    } else if delete {
        crate::library_sync_conflicts::ConflictResolution::Delete
    } else {
        let Some(choice) = positionals.get(1) else {
            return Err(AppError::Message(usage.into()));
        };
        crate::library_sync_conflicts::ConflictResolution::Decide(choice.clone())
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(resolved) = submit(
        &locations,
        &crate::maintenance::SyncResolve { id, resolution },
        json,
    )?
    else {
        return Ok(());
    };
    if json {
        print_json(&resolved)?;
    } else {
        println!("已解决冲突 {}：采用 {}", resolved.id, resolved.resolution);
    }
    Ok(())
}

/// 前台运行新版自动同步：启动即同步一次，失败后按指数退避重试，长期运行直到进程结束。
pub fn library_sync_watch(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-sync-watch"));
    let json = args.iter().any(|arg| arg == "--json");
    for arg in args {
        if arg != "--json" {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    crate::legacy_migration::check_isolation_containment(&locations)?;
    if !crate::legacy_migration::library_initialized(&locations) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let timing = crate::library_auto_sync::timing();
    let stop = std::sync::atomic::AtomicBool::new(false);
    use std::io::Write;
    crate::library_auto_sync::run_loop(&locations, &timing, &stop, |event| {
        let mut event = event.clone();
        external_view::value(&mut event);
        if json {
            println!("{event}");
        } else {
            println!("{}", crate::library_auto_sync::describe_event(&event));
        }
        let _ = std::io::stdout().flush();
    })
}

fn install_status_text(status: &str) -> &str {
    match status {
        "ready" => "可安装",
        "installed" => "已安装",
        "needsChoice" => "需要选择变体",
        "noMatch" => "无匹配变体",
        "blocked" => "未通过验证闸门",
        "alreadyInstalled" => "已安装过",
        "skipped" => "已跳过",
        "failed" => "安装失败",
        other => other,
    }
}

struct DistributionCliArgs {
    skill: String,
    targets: Vec<String>,
    removes: Vec<String>,
    replaces: Vec<String>,
    choices: Vec<(String, String)>,
    preview_id: Option<String>,
    select: Vec<String>,
    deselect: Vec<String>,
    json: bool,
}

fn parse_distribution_cli(
    args: &[String],
    install_command: bool,
) -> AppResult<DistributionCliArgs> {
    let json = args.iter().any(|arg| arg == "--json");
    if install_command && args.iter().any(|arg| arg == "--yes") {
        return Err(AppError::Message(
            "library-install 已改为预览加确认：先不带 --yes 运行查看预览，再加 --preview-id <预览编号> 确认".to_string(),
        ));
    }
    let mut skill: Option<String> = None;
    let mut targets = Vec::new();
    let mut removes = Vec::new();
    let mut replaces = Vec::new();
    let mut choices = Vec::new();
    let mut preview_id = None;
    let mut select = Vec::new();
    let mut deselect = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--target" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --target 的值".into()));
                };
                targets.push(value.clone());
            }
            "--remove" if !install_command => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --remove 的值".into()));
                };
                removes.push(value.clone());
            }
            "--replace" if !install_command => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --replace 的值".into()));
                };
                replaces.push(value.clone());
            }
            "--variant" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --variant 的值".into()));
                };
                let Some((target, variant)) = value.split_once('=') else {
                    return Err(AppError::Message("--variant 应为 <目标>=<变体>".into()));
                };
                if target.is_empty() || variant.is_empty() {
                    return Err(AppError::Message("--variant 应为 <目标>=<变体>".into()));
                }
                choices.push((target.to_string(), variant.to_string()));
            }
            "--preview-id" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --preview-id 的值".into()));
                };
                if preview_id.replace(value.clone()).is_some() {
                    return Err(AppError::Message("--preview-id 只能指定一次".into()));
                }
            }
            "--select" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --select 的值".into()));
                };
                select.push(value.clone());
            }
            "--deselect" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --deselect 的值".into()));
                };
                deselect.push(value.clone());
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if skill.is_some() {
                    return Err(AppError::Message(format!("多余的 Skill 参数：{value}")));
                }
                skill = Some(value.to_string());
            }
        }
        index += 1;
    }
    let command = if install_command {
        "library-install"
    } else {
        "library-distribute"
    };
    let Some(skill) = skill else {
        let usage = if install_command {
            format!(
                "用法: skills-manager {command} <Skill> --target <目标>... [--variant <目标>=<变体>]... [--preview-id <编号> [--select <项>]... [--deselect <项>]...] [--json]"
            )
        } else {
            format!(
                "用法: skills-manager {command} <Skill> (--target <目标>... | --remove <目标>... | --replace <目标>...) [--variant <目标>=<变体>]... [--preview-id <编号> [--select <项>]... [--deselect <项>]...] [--json]"
            )
        };
        return Err(AppError::Message(usage));
    };
    if preview_id.is_none() && (!select.is_empty() || !deselect.is_empty()) {
        return Err(AppError::Message(
            "--select/--deselect 只能与 --preview-id 一起使用".to_string(),
        ));
    }
    Ok(DistributionCliArgs {
        skill,
        targets,
        removes,
        replaces,
        choices,
        preview_id,
        select,
        deselect,
        json,
    })
}

fn distribution_action_text(action: &str) -> &str {
    match action {
        "install" => "新安装",
        "update" => "更新",
        "remove" => "移除",
        "keep" => "保持",
        "pin" => "固定",
        "rollback" => "回退",
        "unpin" => "取消固定",
        "register" => "接管登记",
        "replace" => "替换",
        "keepLocal" => "保留本机内容",
        other => other,
    }
}

fn print_distribution_diff(item: &crate::distribution::DistributionItem) {
    let Some(diff) = &item.diff else {
        return;
    };
    println!(
        "    差异：新增 {}，删除 {}，修改 {}",
        diff.added.len(),
        diff.removed.len(),
        diff.modified.len()
    );
    for path in &diff.added {
        println!("      + {path}");
    }
    for path in &diff.removed {
        println!("      - {path}");
    }
    for path in &diff.modified {
        println!("      ~ {path}");
    }
}

fn print_distribution_preview(preview: &crate::distribution::DistributionPreview) {
    if preview.executed {
        println!("{} 的分发结果：", preview.skill);
    } else {
        println!("{} 的分发预览（未写入）：", preview.skill);
    }
    for group in &preview.groups {
        println!("{}（{}）：", group.target_name, group.target);
        for id in &group.items {
            let Some(item) = preview.items.iter().find(|item| &item.id == id) else {
                continue;
            };
            let checkbox = if item.default_selected { "[x]" } else { "[ ]" };
            println!(
                "  {} {} — {}",
                checkbox,
                item.id,
                distribution_action_text(&item.action)
            );
            println!("    原因：{}", item.cause);
            println!("    状态：{}", install_status_text(&item.install.status));
            if let Some(result) = &item.result {
                let text = match result.as_str() {
                    "succeeded" => "成功",
                    "skipped" => "跳过",
                    "failed" => "失败",
                    other => other,
                };
                println!("    结果：{text}");
            }
            if let Some(reason) = &item.install.reason {
                println!("    说明：{reason}");
            }
            for link in &item.install.outside_links {
                println!("    越界链接：{} → {}", link.path, link.target);
            }
            let from = item.from_revision.as_deref().unwrap_or("（无）");
            let to = item.install.revision.as_deref().unwrap_or("（移除）");
            println!("    修订：{from} → {to}");
            if let Some(variant) = &item.install.variant {
                println!(
                    "    变体：{variant}（版本 {}）",
                    item.install.version.as_deref().unwrap_or("")
                );
            }
            print_distribution_diff(item);
            if let Some(backup) = &item.backup {
                println!("    备份：{}", backup.path);
            }
            if let Some(method) = &item.method {
                println!("    方式：{method}");
            }
            if let Some(path) = &item.install.path {
                println!("    目录：{path}");
            }
            if !item.install.candidates.is_empty() {
                println!("    可选变体：{}", item.install.candidates.join("、"));
            }
        }
    }
    if let Some(summary) = &preview.summary {
        println!(
            "汇总：成功 {}，跳过 {}，失败 {}",
            summary.succeeded, summary.skipped, summary.failed
        );
    }
}

/// 命令行的预览编号与勾选项；没有预览编号就只是查看。
pub(crate) fn cli_choice(
    preview_id: Option<String>,
    select: Vec<String>,
    deselect: Vec<String>,
) -> crate::maintenance::Choice {
    crate::maintenance::Choice {
        looking: preview_id.is_none(),
        preview_id,
        select,
        deselect,
    }
}

fn run_distribution_cli(args: &[String], install_command: bool) -> AppResult<()> {
    attach_console_if_needed(Some(if install_command {
        "library-install"
    } else {
        "library-distribute"
    }));
    let parsed = parse_distribution_cli(args, install_command)?;
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let op = crate::maintenance::Distribute {
        skill: parsed.skill,
        targets: parsed.targets,
        removes: parsed.removes,
        replaces: parsed.replaces,
        choices: parsed.choices,
        choice: cli_choice(parsed.preview_id, parsed.select, parsed.deselect),
    };
    let ctx = crate::change_gate::Ctx::new(&locations, None);
    let show = || {
        let preview = op.preview(&ctx)?;
        print_distribution_preview(&preview);
        println!(
            "确认：重新运行同一命令并加 --preview-id {}；可用 --select <项> 勾选，--deselect <项> 取消勾选。",
            preview.preview_id
        );
        Ok(())
    };
    let Some(preview) = submit_with(&ctx, &op, parsed.json, show)? else {
        return Ok(());
    };
    if parsed.json {
        print_json(&preview)?;
    } else {
        print_distribution_preview(&preview);
    }
    Ok(())
}

/// 预览或按编号确认资源库 Skill 到本机 Harness 的安装/更新。
pub fn library_install(args: &[String]) -> AppResult<()> {
    run_distribution_cli(args, true)
}

/// 预览或按编号确认统一分发（安装、更新与移除）。
pub fn library_distribute(args: &[String]) -> AppResult<()> {
    run_distribution_cli(args, false)
}

struct VersionCliArgs {
    skills: Vec<String>,
    targets: Vec<String>,
    version: Option<String>,
    revision: Option<String>,
    preview_id: Option<String>,
    select: Vec<String>,
    deselect: Vec<String>,
    json: bool,
}

fn parse_version_cli(
    args: &[String],
    positional_command: Option<&str>,
) -> AppResult<VersionCliArgs> {
    let json = args.iter().any(|arg| arg == "--json");
    let mut positional = Vec::new();
    let mut skills = Vec::new();
    let mut targets = Vec::new();
    let mut version = None;
    let mut revision = None;
    let mut preview_id = None;
    let mut select = Vec::new();
    let mut deselect = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--skill" if positional_command.is_none() => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --skill 的值".into()));
                };
                skills.push(value.clone());
            }
            "--target" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --target 的值".into()));
                };
                targets.push(value.clone());
            }
            "--version" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --version 的值".into()));
                };
                if version.replace(value.clone()).is_some() {
                    return Err(AppError::Message("--version 只能指定一次".into()));
                }
            }
            "--revision" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --revision 的值".into()));
                };
                if revision.replace(value.clone()).is_some() {
                    return Err(AppError::Message("--revision 只能指定一次".into()));
                }
            }
            "--preview-id" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --preview-id 的值".into()));
                };
                if preview_id.replace(value.clone()).is_some() {
                    return Err(AppError::Message("--preview-id 只能指定一次".into()));
                }
            }
            "--select" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --select 的值".into()));
                };
                select.push(value.clone());
            }
            "--deselect" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --deselect 的值".into()));
                };
                deselect.push(value.clone());
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                if positional_command.is_none() || !positional.is_empty() {
                    return Err(AppError::Message(format!("未知参数：{value}")));
                }
                positional.push(value.to_string());
            }
        }
        index += 1;
    }
    if let Some(command) = positional_command {
        if positional.len() != 1 || targets.is_empty() {
            return Err(AppError::Message(format!(
                "用法: skills-manager {command} <Skill> --target <目标>... [--preview-id <编号>] [--json]"
            )));
        }
        skills = positional;
    } else if !positional.is_empty() {
        return Err(AppError::Message(
            "library-update 请用 --skill <名> 指定 Skill".to_string(),
        ));
    }
    if preview_id.is_none() && (!select.is_empty() || !deselect.is_empty()) {
        return Err(AppError::Message(
            "--select/--deselect 只能与 --preview-id 一起使用".to_string(),
        ));
    }
    Ok(VersionCliArgs {
        skills,
        targets,
        version,
        revision,
        preview_id,
        select,
        deselect,
        json,
    })
}

fn print_version_preview(preview: &crate::install_versions::VersionPreview) {
    let operation = match preview.operation {
        crate::install_versions::VersionOperation::Update => "批量更新",
        crate::install_versions::VersionOperation::Pin => "固定",
        crate::install_versions::VersionOperation::Unpin => "取消固定",
        crate::install_versions::VersionOperation::Rollback => "回退",
    };
    if preview.executed {
        println!("{operation}结果：");
    } else {
        println!("{operation}预览（未写入）：");
    }
    for group in &preview.groups {
        println!("{}（{}）：", group.target_name, group.target);
        for id in &group.items {
            let Some(item) = preview.items.iter().find(|item| &item.id == id) else {
                continue;
            };
            let checkbox = if item.default_selected { "[x]" } else { "[ ]" };
            println!(
                "  {} {} — {}",
                checkbox,
                item.id,
                distribution_action_text(&item.action)
            );
            println!("    原因：{}", item.cause);
            println!("    状态：{}", install_status_text(&item.install.status));
            if let Some(result) = &item.result {
                let text = match result.as_str() {
                    "succeeded" => "成功",
                    "skipped" => "跳过",
                    "failed" => "失败",
                    other => other,
                };
                println!("    结果：{text}");
            }
            if let Some(reason) = &item.install.reason {
                println!("    说明：{reason}");
            }
            let from = item.from_revision.as_deref().unwrap_or("（无）");
            let to = item.install.revision.as_deref().unwrap_or("（无）");
            println!("    修订：{from} → {to}");
            if let Some(variant) = &item.install.variant {
                println!(
                    "    变体：{variant}（版本 {}）",
                    item.install.version.as_deref().unwrap_or("")
                );
            }
            print_distribution_diff(item);
            if let Some(method) = &item.method {
                println!("    方式：{method}");
            }
            if let Some(path) = &item.install.path {
                println!("    目录：{path}");
            }
        }
    }
    if !preview.executed {
        println!(
            "确认：重新运行同一命令并加 --preview-id {}；可用 --select <项> 勾选，--deselect <项> 取消勾选。",
            preview.preview_id
        );
    }
    if let Some(summary) = &preview.summary {
        println!(
            "汇总：成功 {}，跳过 {}，失败 {}",
            summary.succeeded, summary.skipped, summary.failed
        );
    }
}

fn run_version_cli(
    args: &[String],
    operation: crate::install_versions::VersionOperation,
    command: &'static str,
) -> AppResult<()> {
    attach_console_if_needed(Some(command));
    let positional_command = match operation {
        crate::install_versions::VersionOperation::Pin => Some("library-pin"),
        crate::install_versions::VersionOperation::Unpin => Some("library-unpin"),
        crate::install_versions::VersionOperation::Rollback => Some("library-rollback"),
        crate::install_versions::VersionOperation::Update => None,
    };
    let parsed = parse_version_cli(args, positional_command)?;
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let op = crate::maintenance::Versions {
        operation,
        skills: parsed.skills,
        targets: parsed.targets,
        version: parsed.version,
        revision: parsed.revision,
        choice: cli_choice(parsed.preview_id, parsed.select, parsed.deselect),
    };
    let ctx = crate::change_gate::Ctx::new(&locations, None);
    let show = || {
        print_version_preview(&op.preview(&ctx)?);
        Ok(())
    };
    let Some(preview) = submit_with(&ctx, &op, parsed.json, show)? else {
        return Ok(());
    };
    if parsed.json {
        print_json(&preview)?;
    } else {
        print_version_preview(&preview);
    }
    Ok(())
}

/// 预览或按编号确认本机安装批量更新。
pub fn library_update(args: &[String]) -> AppResult<()> {
    run_version_cli(
        args,
        crate::install_versions::VersionOperation::Update,
        "library-update",
    )
}

/// 预览或按编号确认把本机安装固定在当前或指定修订。
pub fn library_pin(args: &[String]) -> AppResult<()> {
    run_version_cli(
        args,
        crate::install_versions::VersionOperation::Pin,
        "library-pin",
    )
}

/// 预览或按编号确认取消固定并恢复跟随推荐。
pub fn library_unpin(args: &[String]) -> AppResult<()> {
    run_version_cli(
        args,
        crate::install_versions::VersionOperation::Unpin,
        "library-unpin",
    )
}

/// 预览或按编号确认把本机安装回退到旧版本并固定。
pub fn library_rollback(args: &[String]) -> AppResult<()> {
    run_version_cli(
        args,
        crate::install_versions::VersionOperation::Rollback,
        "library-rollback",
    )
}

struct UpstreamCliArgs {
    skills: Vec<String>,
    preview_id: Option<String>,
    select: Vec<String>,
    deselect: Vec<String>,
    json: bool,
}

fn parse_upstream_cli(args: &[String]) -> AppResult<UpstreamCliArgs> {
    let json = args.iter().any(|arg| arg == "--json");
    let mut skills = Vec::new();
    let mut preview_id = None;
    let mut select = Vec::new();
    let mut deselect = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--skill" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --skill 的值".into()));
                };
                skills.push(value.clone());
            }
            "--preview-id" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --preview-id 的值".into()));
                };
                if preview_id.replace(value.clone()).is_some() {
                    return Err(AppError::Message("--preview-id 只能指定一次".into()));
                }
            }
            "--select" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --select 的值".into()));
                };
                select.push(value.clone());
            }
            "--deselect" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --deselect 的值".into()));
                };
                deselect.push(value.clone());
            }
            value => return Err(AppError::Message(format!("未知参数：{value}"))),
        }
        index += 1;
    }
    if preview_id.is_none() && (!select.is_empty() || !deselect.is_empty()) {
        return Err(AppError::Message(
            "--select/--deselect 只能与 --preview-id 一起使用".to_string(),
        ));
    }
    Ok(UpstreamCliArgs {
        skills,
        preview_id,
        select,
        deselect,
        json,
    })
}

fn upstream_status_text(status: &str) -> &str {
    match status {
        "updateAvailable" => "可更新",
        "upToDate" => "已最新",
        "locallyModified" => "本机已修改",
        "failed" => "失败",
        other => other,
    }
}

fn upstream_result_text(status: &str) -> &str {
    match status {
        "advanced" => "已推进推荐",
        "imported" => "已入库（待验证）",
        "skipped" => "跳过",
        "failed" => "失败",
        other => other,
    }
}

fn print_upstream_preview(preview: &crate::library_upstream::UpstreamPreview) {
    if preview.executed {
        println!("上游更新结果：");
    } else {
        println!("上游更新检查（未写入）：");
    }
    for item in &preview.items {
        let checkbox = if item.default_selected { "[x]" } else { "[ ]" };
        println!(
            "  {} {}/{} — {}",
            checkbox,
            item.skill,
            item.variant,
            upstream_status_text(&item.status)
        );
        if let Some(source) = &item.source {
            let reference = source.git_ref.as_deref().unwrap_or("默认分支");
            let commit = source
                .commit
                .as_deref()
                .map(|commit| commit.chars().take(12).collect::<String>())
                .unwrap_or_else(|| "未知".to_string());
            println!(
                "    来源：{} · {}（{} @ {}）",
                source.source_url,
                source.relative_path.as_deref().unwrap_or("."),
                reference,
                commit
            );
        }
        if let (Some(current), Some(upstream)) = (&item.current, &item.upstream) {
            println!(
                "    推荐：{}（{}）→ 上游：{}（{}），提交 {}",
                current.version,
                current.revision,
                upstream.version,
                upstream.revision,
                upstream.commit.chars().take(12).collect::<String>()
            );
        }
        println!(
            "    差异：新增 {}，删除 {}，修改 {}",
            item.added.len(),
            item.removed.len(),
            item.modified.len()
        );
        println!("    说明：{}", item.reason);
        if let Some(result) = &item.result {
            println!("    结果：{}", upstream_result_text(&result.status));
            if let Some(reason) = &result.reason {
                println!("    结果说明：{reason}");
            }
        }
    }
    if !preview.executed {
        println!(
            "确认：重新运行同一命令并加 --preview-id {}；可用 --select <项> 勾选，--deselect <项> 取消勾选。",
            preview.preview_id
        );
    }
    if let Some(summary) = &preview.summary {
        println!(
            "汇总：推进 {}，入库待验证 {}，跳过 {}，失败 {}",
            summary.advanced, summary.imported, summary.skipped, summary.failed
        );
    }
}

/// 只读检查上游更新，或按编号确认勾选的更新项。
pub fn library_upstream_check(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-upstream-check"));
    let parsed = parse_upstream_cli(args)?;
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let op = crate::maintenance::Upstream {
        skills: parsed.skills,
        choice: cli_choice(parsed.preview_id, parsed.select, parsed.deselect),
    };
    let ctx = crate::change_gate::Ctx::new(&locations, None);
    let show = || {
        print_upstream_preview(&op.preview(&ctx)?);
        Ok(())
    };
    let Some(preview) = submit_with(&ctx, &op, parsed.json, show)? else {
        return Ok(());
    };
    if parsed.json {
        print_json(&preview)?;
    } else {
        print_upstream_preview(&preview);
    }
    Ok(())
}

fn print_registrations(preview: &crate::distribution::RegistrationPreview) {
    if preview.items.is_empty() {
        println!("没有待登记的副本");
        return;
    }
    println!(
        "已接管、待登记的副本（共 {} 个）{}：",
        preview.items.len(),
        if preview.executed { "登记结果" } else { "，未写入" }
    );
    for row in &preview.items {
        let install = &row.item.install;
        println!(
            "  {} — {}",
            row.item.id,
            match row.item.result.as_deref() {
                Some("succeeded") => "已登记",
                Some("failed") => "登记失败",
                Some(_) => "未登记",
                None if row.item.selectable => "可登记",
                None => "不能登记",
            }
        );
        println!("    目录 {}", install.path.as_deref().unwrap_or(""));
        if let Some(reason) = &install.reason {
            println!("    说明：{reason}");
        }
    }
    match &preview.summary {
        Some(summary) => println!(
            "汇总：成功 {}，跳过 {}，失败 {}",
            summary.succeeded, summary.skipped, summary.failed
        ),
        None => println!(
            "全部登记请使用 --preview-id {} --all",
            preview.preview_id
        ),
    }
}

/// `--preview-id`、`--all`、`--select`、`--deselect` 与 `--json`。
struct BatchArgs {
    json: bool,
    all: bool,
    preview_id: Option<String>,
    select: Vec<String>,
    deselect: Vec<String>,
}

fn batch_args(args: &[String]) -> AppResult<BatchArgs> {
    let (mut json, mut all) = (false, false);
    let (mut preview_id, mut select, mut deselect) = (None, Vec::new(), Vec::new());
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let mut value = || {
            rest.next()
                .cloned()
                .ok_or_else(|| AppError::Message(format!("缺少 {arg} 的值")))
        };
        match arg.as_str() {
            "--json" => json = true,
            "--all" => all = true,
            "--preview-id" => preview_id = Some(value()?),
            "--select" => select.push(value()?),
            "--deselect" => deselect.push(value()?),
            other => return Err(AppError::Message(format!("未知参数：{other}"))),
        }
    }
    if preview_id.is_none() && (all || !select.is_empty() || !deselect.is_empty()) {
        return Err(AppError::Message(
            "--all、--select 与 --deselect 只能与 --preview-id 一起使用".to_string(),
        ));
    }
    Ok(BatchArgs {
        json,
        all,
        preview_id,
        select,
        deselect,
    })
}

fn print_stale_records(preview: &crate::stale_records::StaleRecordsPreview) {
    if preview.items.is_empty() {
        println!("没有失效的记录");
        return;
    }
    println!(
        "{}（共 {} 条）：",
        if preview.executed { "已清理的失效记录" } else { "记录已失效，未清理" },
        preview.items.len()
    );
    for item in &preview.items {
        println!(
            "  {} — {} → {}（{}）",
            item.id, item.skill, item.harness_name, item.kind_name
        );
        println!("    目录 {}", item.path);
        println!("    {}", item.reason);
    }
    match &preview.backup {
        Some(backup) => println!(
            "已清理 {} 条；清理前的 state.json 备份在 {backup}",
            preview.removed.unwrap_or_default()
        ),
        None => println!(
            "清理前会自动备份 state.json；全部清理请使用 --preview-id {} --all",
            preview.preview_id
        ),
    }
}

/// 清理旧状态里目标已不存在的记录：不带 --preview-id 只读预览。
pub fn stale_records_clean(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("stale-records-clean"));
    let BatchArgs { json, all, preview_id, mut select, deselect } = batch_args(args)?;
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let ctx = crate::change_gate::Ctx::new(&locations, None);
    if all {
        let items = crate::stale_records::preview(&locations)?.items;
        select.extend(items.into_iter().map(|item| item.id));
    }
    let op = crate::maintenance::StaleRecordsClean {
        choice: cli_choice(preview_id, select, deselect),
    };
    let show = || {
        print_stale_records(&op.preview(&ctx)?);
        Ok(())
    };
    let Some(preview) = submit_with(&ctx, &op, json, show)? else {
        return Ok(());
    };
    if json {
        print_json(&preview)?;
    } else {
        print_stale_records(&preview);
    }
    Ok(())
}

/// 批量登记接管待确认的副本：不带 --preview-id 只读预览。
pub fn library_takeover_register(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-takeover-register"));
    let BatchArgs { json, all, preview_id, mut select, deselect } = batch_args(args)?;
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let ctx = crate::change_gate::Ctx::new(&locations, None);
    if all {
        select.extend(
            crate::distribution::preview_registrations(&locations)?
                .items
                .into_iter()
                .filter(|row| row.item.selectable)
                .map(|row| row.item.id),
        );
    }
    let op = crate::maintenance::TakeoverRegister {
        choice: cli_choice(preview_id, select, deselect),
    };
    let show = || {
        print_registrations(&op.preview(&ctx)?);
        Ok(())
    };
    let Some(preview) = submit_with(&ctx, &op, json, show)? else {
        return Ok(());
    };
    if json {
        print_json(&preview)?;
    } else {
        print_registrations(&preview);
    }
    Ok(())
}

fn counts_text(counts: &crate::local_copies::Counts) -> String {
    let mut parts = vec![format!("共 {} 个 Skill", counts.total)];
    for (name, count) in [
        ("自己目录", counts.direct),
        ("共享目录", counts.shared),
        ("其他 Harness 的目录", counts.foreign),
        ("其中未接管", counts.unmanaged),
        ("另有系统内置（不计入）", counts.system),
        ("应用内置（不计入）", counts.builtin),
    ] {
        if count > 0 {
            parts.push(format!("{name} {count}"));
        }
    }
    parts.join("，")
}

/// 只读列出本机 Harness、资源库独立安装记录与未登记的本地副本。
pub fn library_installs(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("library-installs"));
    let json = args.iter().any(|arg| arg == "--json");
    let mut skill: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--skill" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --skill 的值".into()));
                };
                skill = Some(value.clone());
            }
            value if value.starts_with('-') => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
            value => {
                return Err(AppError::Message(format!("未知参数：{value}")));
            }
        }
        index += 1;
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let listing = crate::library_install::list_installs(&locations, skill.as_deref())?;
    if json {
        print_json(&listing)?;
        return Ok(());
    }
    println!("本机 Harness（共 {} 个）：", listing.harnesses.len());
    for harness in &listing.harnesses {
        let supported = if harness.supported {
            "支持"
        } else {
            "暂不支持"
        };
        println!(
            "  {}（{}，{}）{}",
            harness.target_name, harness.target, supported, harness.skills_path
        );
        if let Some(root) = &harness.install_root {
            println!("    新安装写到 {root}");
        }
        println!("    {}", counts_text(&harness.counts));
        if let Some(reason) = &harness.read_error {
            println!("    读取失败：{reason}");
        }
        for warning in &harness.warnings {
            println!("    提示：{}（{}）", warning.message, warning.path);
        }
    }
    for notice in &listing.notices {
        println!("  {}：{}", notice.target_name, notice.message);
    }
    println!("安装记录（共 {} 条）：", listing.installs.len());
    for view in &listing.installs {
        let record = &view.record;
        println!(
            "  {} → {}（{}）：{} / {} / {}",
            record.skill,
            record.target_name,
            record.target,
            record.variant,
            record.version,
            record.revision
        );
        println!(
            "    模式：{}",
            if record.mode == "pinned" {
                "固定"
            } else {
                "跟随推荐"
            }
        );
        println!("    目录 {}", record.path);
        for hint in &view.hints {
            println!("    提示：{}", hint.message);
        }
    }
    println!(
        "未登记的本地副本（共 {} 个）：",
        listing.local_copies.len()
    );
    for copy in &listing.local_copies {
        println!(
            "  {} → {}（{}）：{}",
            copy.skill,
            copy.target_name,
            copy.target,
            match copy.state.as_str() {
                "registrable" => "可登记",
                "linked" => "链接",
                "renamed" => "目录名不同",
                "modified" => "内容不同",
                "unmanaged" => "未接管",
                _ => "读取失败",
            }
        );
        println!("    目录 {}", copy.path);
        println!("    {}", copy.reason);
    }
    println!("更新建议（共 {} 条）：", listing.update_suggestions.len());
    for suggestion in &listing.update_suggestions {
        print!(
            "  {} → {}：{} → {}（{}）",
            suggestion.skill,
            suggestion.target_name,
            suggestion.from_version,
            suggestion.version,
            suggestion.revision
        );
        if suggestion.status == "ready" {
            println!("可更新");
        } else {
            println!("被阻止：{}", suggestion.reason.as_deref().unwrap_or(""));
        }
    }
    Ok(())
}

/// 迁移预览：备份旧版数据并输出预览，绝不构造 AppService、不改动任何 Harness。
pub fn migration_preview(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("migration-preview"));
    let json = args.iter().any(|a| a == "--json");
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let preview = crate::legacy_migration::prepare_preview(&locations)?;
    if json {
        print_json(&preview)?;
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
        let revision = s.revision.chars().take(19).collect::<String>();
        if let Some(group) = &s.pending_group {
            println!(
                "  {} → 同名待决定（组 {}）/ 版本 {} / 修订 {}{}",
                s.legacy_dir, group, s.version, revision, merged
            );
        } else {
            println!(
                "  {} → Skill {} / 变体 通用 / 版本 {} / 修订 {}{}",
                s.legacy_dir,
                s.skill.as_deref().unwrap_or(""),
                s.version,
                revision,
                merged
            );
        }
        for link in &s.materialized_links {
            println!(
                "    链接 {} → {} 将复制成普通文件（旧中枢里的原链接不动）",
                link.path, link.target
            );
        }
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
    println!("同名待决定（确认迁移时需对每份分别选择 history / variant / separate）：");
    if preview.name_conflicts.is_empty() {
        println!("  （无）");
    }
    for conflict in &preview.name_conflicts {
        println!("  组 {}：", conflict.group);
        for (index, member) in conflict.members.iter().enumerate() {
            println!(
                "    [{}] {} 版本 {} 修订 {}{}",
                index + 1,
                member.legacy_dirs.join("、"),
                member.version,
                member.revision.chars().take(19).collect::<String>(),
                if member.primary {
                    "（锚点，固定为通用变体）"
                } else {
                    ""
                }
            );
            for source in &member.sources {
                println!(
                    "      来源：{}；来源记录 {}；修改时间 {}",
                    source.legacy_path,
                    source
                        .source
                        .as_ref()
                        .map(|source| source.source_url.as_str())
                        .unwrap_or("无"),
                    source.modified_at.as_deref().unwrap_or("未知")
                );
            }
        }
        for diff in &conflict.diffs {
            println!(
                "    与主修订的差异 {}：新增 {} 个、删除 {} 个、修改 {} 个文件",
                diff.other_legacy_dir,
                diff.added.len(),
                diff.removed.len(),
                diff.modified.len()
            );
            for modified in &diff.modified {
                println!("      {}：{}", modified.path, modified.summary);
                if let Some(line_diff) = &modified.line_diff {
                    for line in line_diff.lines() {
                        println!("        {line}");
                    }
                }
            }
        }
    }
    println!("无法识别的项（原样保留在备份中）：");
    if preview.unrecognized.is_empty() {
        println!("  （无）");
    }
    for u in &preview.unrecognized {
        println!("  {}（{}）：{}", u.item, u.path, u.reason);
    }
    let decide_hint = preview
        .name_conflicts
        .iter()
        .flat_map(|conflict| conflict.members.iter().skip(1))
        .filter_map(|member| member.legacy_dirs.first())
        .map(|legacy_dir| format!(" --decide {legacy_dir}=<history|variant|separate>"))
        .collect::<String>();
    println!(
        "未确认迁移：旧版数据、旧中枢与 Harness 均未改动。确认迁移：migration-confirm --preview-id {}{}",
        preview.preview_id, decide_hint
    );
    Ok(())
}

/// 确认迁移：校验预览编号与备份后初始化新版资源库；绝不构造 AppService、不写 Harness。
pub fn migration_confirm(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("migration-confirm"));
    let json = args.iter().any(|a| a == "--json");
    let mut preview_id: Option<String> = None;
    let mut decisions = std::collections::BTreeMap::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" => {}
            "--preview-id" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --preview-id 的值".into()));
                };
                preview_id = Some(value.clone());
            }
            "--decide" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(AppError::Message("缺少 --decide 的值".into()));
                };
                let Some((group, choice)) = value.rsplit_once('=') else {
                    return Err(AppError::Message(
                        "--decide 应为 <旧目录名>=<history|variant|separate>".into(),
                    ));
                };
                let Some(choice) = crate::library::ConflictChoice::parse(choice) else {
                    return Err(AppError::Message(format!(
                        "非法的同名组选择：{choice}（可选 history、variant、separate）"
                    )));
                };
                decisions.insert(group.to_string(), choice);
            }
            other => {
                return Err(AppError::Message(format!("未知参数：{other}")));
            }
        }
        index += 1;
    }
    let Some(preview_id) = preview_id else {
        return Err(AppError::Message(
            "缺少 --preview-id：请先运行 migration-preview，并回传其中的预览编号".into(),
        ));
    };
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let Some(outcome) = submit(
        &locations,
        &crate::maintenance::MigrationConfirm {
            preview_id,
            decisions,
        },
        json,
    )
    // 迁移写入时的失败自带说明；其余读写错误都发生在开始迁移之前（扫描旧数据、登记确认码）。
    .map_err(|error| match error {
        AppError::Io(error) => AppError::Message(format!(
            "迁移失败：{error}；尚未开始迁移，未做任何改动（数据目录 {}）",
            locations.data_dir.display()
        )),
        other => other,
    })?
    else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
        return Ok(());
    }
    match outcome {
        crate::library::ConfirmOutcome::Migrated {
            library,
            skills,
            revisions,
            harness_tags,
        } => {
            println!("已初始化新版资源库：{library}（{skills} 个 Skill，{revisions} 个修订）");
            println!("本机 Harness 标签：{harness_tags}");
            println!("确认迁移未上传任何内容、未改动任何 Harness；分发到 Harness 仍需走分发预览。");
        }
        crate::library::ConfirmOutcome::AlreadyInitialized { library } => {
            println!("新版资源库已初始化（{library}），不重复迁移。");
        }
    }
    Ok(())
}

/// 只读资源库迁移状态。
pub fn migration_status(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("migration-status"));
    let json = args.iter().any(|a| a == "--json");
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let status = crate::library::migration_status(&locations);
    if json {
        print_json(&status)?;
        return Ok(());
    }
    if let Some(library) = &status.library {
        println!(
            "新版资源库：已初始化（{}，迁移自备份 {}）",
            library.path,
            library.backup.as_deref().unwrap_or("未知")
        );
    } else {
        println!("新版资源库：未初始化");
    }
    println!("需要迁移预览：{}", if status.needs_preview { "是" } else { "否" });
    Ok(())
}

/// 列出回退带不走的新版安装与 MCP 写入；回退前给出卸载命令，回退后只能提示自行清理。
fn print_left_behind(left: &crate::library::LeftBehind, before: bool) {
    if left.is_empty() {
        return;
    }
    if before {
        println!("回退不会改动 Harness。以下是新版装到 Harness 的内容，建议先卸载再回退，回退后安装记录会随资源库移走，无法再用下列命令卸载：");
    } else {
        println!("回退没有改动 Harness，以下内容仍留在原处，需要自行清理：");
    }
    let next = |command: &str| {
        if before {
            format!("；卸载：{command}")
        } else {
            String::new()
        }
    };
    for install in &left.harness_installs {
        println!(
            "  技能 {} → {}（{}）{}{}",
            install.skill,
            install.target_name,
            install.path,
            if install.linked {
                "，链接安装，回退后失效"
            } else {
                ""
            },
            next(&install.next)
        );
    }
    for write in &left.mcp_writes {
        let field = |name: &str| write[name].as_str().unwrap_or("");
        println!(
            "  MCP {} → {}（{}）{}",
            field("server"),
            field("target"),
            field("configPath"),
            next(field("next"))
        );
    }
    for record in &left.unreadable_records {
        println!("  无法读取 {record}；可能还有未列出的安装，请自行检查各 Harness");
    }
}

/// 回退到迁移备份时的旧版数据与旧中枢；不带 --yes 只做只读计划。
pub fn migration_rollback(args: &[String]) -> AppResult<()> {
    attach_console_if_needed(Some("migration-rollback"));
    let json = args.iter().any(|a| a == "--json");
    let yes = args.iter().any(|a| a == "--yes");
    for arg in args {
        if arg != "--json" && arg != "--yes" {
            return Err(AppError::Message(format!("未知参数：{arg}")));
        }
    }
    let locations = crate::legacy_migration::LegacyLocations::from_env()?;
    let plan = crate::library::rollback_plan(&locations)?;
    if !yes {
        if json {
            let mut value = serde_json::to_value(&plan)?;
            value["status"] = serde_json::json!("planned");
            print_json(&value)?;
        } else {
            println!(
                "回退计划：将用备份 {} 恢复旧版数据目录与旧中枢；新版资源库会被移到 data/migration/rollbacks/ 下并标记为未初始化。",
                plan.backup
            );
            print_left_behind(&plan.left_behind, true);
            println!("未执行回退：确认请加 --yes。");
        }
        return Ok(());
    }
    let ctx = crate::change_gate::Ctx::new(&locations, None);
    let show = || {
        println!(
            "回退计划：将用备份 {} 恢复旧版数据目录与旧中枢；新版资源库会被移到 data/migration/rollbacks/ 下并标记为未初始化。",
            plan.backup
        );
        print_left_behind(&plan.left_behind, true);
        Ok(())
    };
    let op = crate::maintenance::MigrationRollback {};
    let Some(outcome) = submit_with(&ctx, &op, json, show)? else {
        return Ok(());
    };
    if json {
        print_json(&outcome)?;
        return Ok(());
    }
    match outcome {
        crate::library::RollbackOutcome::RolledBack {
            backup,
            replaced,
            restored_as_files,
            left_behind,
        } => {
            println!(
                "已回退到备份 {backup} 时的旧版数据与旧中枢；新版资源库已移到 {replaced}/data/library，标记为未初始化。"
            );
            for path in &restored_as_files {
                println!("  {path}：原链接已不在且无权限重建，已恢复为内容相同的普通文件");
            }
            print_left_behind(&left_behind, false);
        }
    }
    Ok(())
}

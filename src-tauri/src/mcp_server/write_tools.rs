//! stdio MCP 的写工具（工单 28）：全部经过 [`crate::change_gate`]，与 CLI、桌面批准共用同一份操作。
//!
//! 外部 Agent 修改内容只能写隔离草稿；其他改动都先返回预览，由用户在这里回传确认码，
//! 或由本人在桌面工作台批准。

use super::{invalid_params, tool_error, tool_success, JsonRpcError};
use crate::{
    change_gate::{self, submit, ChangeOp, Ctx, Entry, Outcome},
    error::{AppError, AppResult},
    install_versions::VersionOperation,
    legacy_migration::LegacyLocations,
    maintenance as ops,
    service::AppService,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::PathBuf, sync::OnceLock};

type Reply = Result<Value, JsonRpcError>;

/// 确认码只在发起它的这个 MCP 进程里有效。
fn session() -> Entry {
    static SESSION: OnceLock<String> = OnceLock::new();
    Entry::Mcp(
        SESSION
            .get_or_init(|| uuid::Uuid::new_v4().simple().to_string())
            .clone(),
    )
}

fn reply<T: Serialize>(result: AppResult<T>) -> Reply {
    let text = result.and_then(|value| Ok(serde_json::to_string_pretty(&value)?));
    Ok(match text {
        Ok(text) => tool_success(text),
        Err(error) => tool_error(error.to_string()),
    })
}

fn locations(service: &AppService) -> AppResult<LegacyLocations> {
    service.locations()
}

/// 经闸门提交；第一次只返回预览和确认码（或待批准申请），带 `confirm_code` 才执行。
fn gated<T: ChangeOp>(
    service: &AppService,
    args: &Value,
    op: &T,
) -> Result<AppResult<Outcome<T::Out>>, JsonRpcError> {
    let code = match args.get("confirm_code") {
        None | Some(Value::Null) => None,
        Some(Value::String(code)) => Some(code.as_str()),
        Some(_) => return Err(invalid_params("参数 'confirm_code' 必须是字符串")),
    };
    Ok(locations(service)
        .and_then(|loc| submit(&Ctx::new(&loc, Some(service)), &session(), op, code)))
}

pub(super) fn change<T: ChangeOp>(service: &AppService, args: &Value, op: &T) -> Reply {
    reply(gated(service, args, op)?.and_then(|outcome| {
        Ok(match outcome {
            Outcome::Done(out) => serde_json::to_value(out)?,
            Outcome::Pending(value) => value,
        })
    }))
}

/// 旧工具 install_skill：换成新版入库或分发后提交。
pub(super) fn legacy_install(
    service: &AppService,
    args: &Value,
    source: &str,
    targets: &[String],
    only: Option<&str>,
) -> Reply {
    use crate::legacy_entry::{install, Install};
    let op = locations(service)
        .and_then(|loc| install(&Ctx::new(&loc, Some(service)), source, targets, only));
    match op {
        Ok(Install::Import(op)) => change(service, args, &op),
        Ok(Install::Distribute(op)) => change(service, args, &op),
        Err(error) => Ok(tool_error(error.to_string())),
    }
}

/// 旧工具 uninstall_skill：换成新版分发的移除后提交。
pub(super) fn legacy_uninstall(
    service: &AppService,
    args: &Value,
    skill: &str,
    targets: &[String],
) -> Reply {
    let op = locations(service).and_then(|loc| {
        let ctx = Ctx::new(&loc, Some(service));
        crate::legacy_entry::uninstall(&ctx, skill, Some(targets), false)
    });
    match op {
        Ok(Some(op)) => change(service, args, &op),
        Ok(None) => Ok(tool_success("没有指定卸载位置，未删除任何内容".to_string())),
        Err(error) => Ok(tool_error(error.to_string())),
    }
}

/// 只写隔离草稿或待审队列的工具：不需要确认码，但与其他写入互斥。
fn direct<T: Serialize>(
    service: &AppService,
    run: impl FnOnce(&LegacyLocations) -> AppResult<T>,
) -> Reply {
    reply(locations(service).and_then(|loc| change_gate::exclusive(&loc, || run(&loc))))
}

fn parse<T: DeserializeOwned>(args: &Value) -> Result<T, JsonRpcError> {
    serde_json::from_value(args.clone()).map_err(|error| {
        let error = error.to_string();
        // 解析错误本身不带字段名：去掉哪个字段后错误不同，就是哪个字段填错了。
        let field = args.as_object().and_then(|map| {
            map.keys().find(|key| {
                let mut rest = map.clone();
                rest.remove(*key);
                serde_json::from_value::<T>(Value::Object(rest))
                    .map_or_else(|other| other.to_string() != error, |_| true)
            })
        });
        invalid_params(&match field {
            Some(field) => format!("参数 '{field}' 不正确：{error}"),
            None => format!("参数不正确：{error}"),
        })
    })
}

#[derive(Deserialize)]
struct Picks {
    preview_id: Option<String>,
    #[serde(default)]
    select: Vec<String>,
    #[serde(default)]
    deselect: Vec<String>,
}

impl From<Picks> for ops::Choice {
    fn from(picks: Picks) -> Self {
        Self {
            preview_id: picks.preview_id,
            looking: false,
            select: picks.select,
            deselect: picks.deselect,
        }
    }
}

/// 不认识的工具返回 `None`。
pub(super) fn call(service: &AppService, name: &str, args: &Value) -> Option<Reply> {
    Some(match name {
        "distribute_library_skill" => distribute_skill(service, args),
        "distribute_library_links" => distribute_links(service, args),
        "distribute_library_mcp" => distribute_mcp(service, args),
        "distribute_maintenance_skills" => distribute_maintenance(service, args),
        "update_library_installs" => versions(service, args, VersionOperation::Update),
        "pin_library_install" => versions(service, args, VersionOperation::Pin),
        "unpin_library_install" => versions(service, args, VersionOperation::Unpin),
        "rollback_library_install" => versions(service, args, VersionOperation::Rollback),
        "apply_library_upstream" => upstream(service, args),
        "add_library_skill" => add_skill(service, args),
        "import_library_skills" => import_skills(service, args),
        "create_draft" | "import_draft" => new_draft(service, name, args),
        "get_draft" | "read_draft_file" | "write_draft_file" | "delete_draft_file"
        | "verify_draft" => draft(service, name, args),
        "promote_draft" => promote_draft(service, args),
        "propose_skill_categories" => propose_categories(service, args),
        "import_library_mcp_servers" => import_mcp(service, args),
        "add_library_mcp_servers" => add_mcp(service, args),
        "fill_library_mcp_server" => fill_mcp(service, args),
        "remove_library_mcp_server" => remove_mcp(service, args),
        "hide_agent" | "hide_harness" => set_agent_hidden(service, args, true),
        "unhide_agent" | "unhide_harness" => set_agent_hidden(service, args, false),
        "list_change_requests" => {
            reply(locations(service).and_then(|loc| {
                change_gate::list_requests(&loc, args["pending_only"] == json!(true))
            }))
        }
        "get_change_request" => get_request(service, args),
        _ => return None,
    })
}

fn distribute_skill(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        name: String,
        #[serde(default)]
        targets: Vec<String>,
        #[serde(default)]
        removes: Vec<String>,
        #[serde(default)]
        replaces: Vec<String>,
        #[serde(default)]
        choices: BTreeMap<String, String>,
        #[serde(flatten)]
        picks: Picks,
    }
    let input: Args = parse(args)?;
    let op = ops::Distribute {
        skill: input.name,
        targets: input.targets,
        removes: input.removes,
        replaces: input.replaces,
        choices: input.choices.into_iter().collect(),
        choice: input.picks.into(),
    };
    change(service, args, &op)
}

fn distribute_links(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        #[serde(default)]
        targets: Vec<String>,
        #[serde(flatten)]
        picks: Picks,
    }
    let input: Args = parse(args)?;
    let op = ops::LinkDistribute {
        targets: input.targets,
        choice: input.picks.into(),
    };
    change(service, args, &op)
}

fn distribute_mcp(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        #[serde(default)]
        targets: Vec<String>,
        #[serde(default)]
        removes: Vec<String>,
        #[serde(flatten)]
        picks: Picks,
    }
    let input: Args = parse(args)?;
    let op = ops::McpDistribute {
        targets: input.targets,
        removes: input.removes,
        choice: input.picks.into(),
    };
    change(service, args, &op)
}

fn distribute_maintenance(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        #[serde(default)]
        targets: Vec<String>,
        #[serde(default)]
        removes: Vec<String>,
        #[serde(flatten)]
        picks: Picks,
    }
    let input: Args = parse(args)?;
    let op = ops::MaintenanceSkills {
        targets: input.targets,
        removes: input.removes,
        choice: input.picks.into(),
    };
    change(service, args, &op)
}

fn versions(service: &AppService, args: &Value, operation: VersionOperation) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        #[serde(default)]
        skills: Vec<String>,
        name: Option<String>,
        #[serde(default)]
        targets: Vec<String>,
        version: Option<String>,
        revision: Option<String>,
        #[serde(flatten)]
        picks: Picks,
    }
    let mut input: Args = parse(args)?;
    if operation != VersionOperation::Update {
        let Some(name) = input.name else {
            return Err(invalid_params("缺失必填参数 'name'"));
        };
        if input.targets.is_empty() {
            return Err(invalid_params("缺失必填参数 'targets'"));
        }
        input.skills = vec![name];
    }
    let op = ops::Versions {
        operation,
        skills: input.skills,
        targets: input.targets,
        version: input.version,
        revision: input.revision,
        choice: input.picks.into(),
    };
    change(service, args, &op)
}

fn upstream(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        #[serde(default)]
        skills: Vec<String>,
        #[serde(flatten)]
        picks: Picks,
    }
    let input: Args = parse(args)?;
    let op = ops::Upstream {
        skills: input.skills,
        choice: input.picks.into(),
    };
    change(service, args, &op)
}

fn add_skill(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        source: PathBuf,
        skill: Option<String>,
    }
    let input: Args = parse(args)?;
    let op = ops::LibraryAdd {
        source: input.source,
        skill: input.skill,
    };
    change(service, args, &op)
}

fn import_skills(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        source: String,
        select: Vec<String>,
        #[serde(default)]
        decisions: Vec<crate::library_import::ImportDecision>,
    }
    let input: Args = parse(args)?;
    let op = ops::LibraryImport {
        source: input.source,
        selected: input.select,
        decisions: input.decisions,
    };
    change(service, args, &op)
}

fn new_draft(service: &AppService, name: &str, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        #[serde(alias = "folder")]
        revision: PathBuf,
    }
    let from: PathBuf = parse::<Args>(args)?.revision;
    direct(service, |loc| {
        if name == "create_draft" {
            crate::library_drafts::create_from_revision(loc, &from.to_string_lossy())
        } else {
            crate::library_drafts::import_folder(loc, &from)
        }
    })
}

fn draft(service: &AppService, name: &str, args: &Value) -> Reply {
    use crate::library_drafts as drafts;
    #[derive(Deserialize)]
    struct Args {
        id: String,
        #[serde(default)]
        path: String,
        content: Option<String>,
        #[serde(default)]
        target: String,
    }
    let input: Args = parse(args)?;
    match name {
        "get_draft" => reply(
            locations(service)
                .and_then(|loc| drafts::show_draft(&loc, &input.id, drafts::draft_now())),
        ),
        "read_draft_file" => reply(
            locations(service)
                .and_then(|loc| drafts::read_draft_file(&loc, &input.id, &input.path)),
        ),
        "write_draft_file" => {
            let Some(content) = input.content else {
                return Err(invalid_params("缺失必填参数 'content'"));
            };
            direct(service, |loc| {
                drafts::write_draft_file(loc, &input.id, &input.path, &content)
            })
        }
        "delete_draft_file" => direct(service, |loc| {
            drafts::delete_draft_file(loc, &input.id, &input.path)
        }),
        // 人工验收结论只能由本人在 CLI 或桌面记录；这里只跑自动验证或返回验收步骤。
        _ => direct(service, |loc| {
            drafts::verify_draft(loc, &input.id, &input.target, None)
        }),
    }
}

fn promote_draft(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        id: String,
        skill: Option<String>,
        variant: Option<String>,
        #[serde(default)]
        targets: Vec<String>,
    }
    let input: Args = parse(args)?;
    let op = ops::DraftPromote {
        id: input.id,
        skill: input.skill,
        variant: input.variant,
        targets: input.targets,
    };
    change(service, args, &op)
}

fn propose_categories(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        skill: String,
        categories: Vec<String>,
        #[serde(default)]
        reason: String,
    }
    let input: Args = parse(args)?;
    direct(service, |loc| {
        crate::library_ai_classify::propose_categories(
            loc,
            &input.skill,
            &input.categories,
            &input.reason,
        )
    })
}

fn import_mcp(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        select: Vec<String>,
        #[serde(default)]
        renames: BTreeMap<String, String>,
    }
    let input: Args = parse(args)?;
    let op = ops::McpImport {
        selections: input
            .select
            .into_iter()
            .map(|id| {
                let rename = input.renames.get(&id).cloned();
                (id, rename)
            })
            .collect(),
    };
    change(service, args, &op)
}

fn add_mcp(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        config: Value,
    }
    let config = match parse::<Args>(args)?.config {
        Value::String(text) => text,
        other => other.to_string(),
    };
    change(service, args, &ops::McpAdd { config })
}

fn fill_mcp(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        name: String,
        #[serde(default)]
        secret_envs: BTreeMap<String, String>,
        #[serde(default)]
        local_paths: BTreeMap<String, String>,
    }
    let input: Args = parse(args)?;
    let secrets = input
        .secret_envs
        .iter()
        .map(|(field, env)| {
            std::env::var(env)
                .ok()
                .filter(|value| !value.is_empty())
                .map(|value| (field.clone(), value))
                .ok_or_else(|| {
                    // 有人会误把密钥本身当成变量名传进来：只复述像变量名的内容。
                    let plain = env
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
                    let name = if plain { env.as_str() } else { "（名称无效）" };
                    AppError::Message(format!("环境变量 {name} 不存在或为空"))
                })
        })
        .collect::<AppResult<BTreeMap<_, _>>>();
    match secrets {
        Err(error) => Ok(tool_error(error.to_string())),
        Ok(secrets) if secrets.is_empty() && input.local_paths.is_empty() => Err(invalid_params(
            "至少需要提供一项 'secret_envs' 或 'local_paths'",
        )),
        Ok(secrets) => change(
            service,
            args,
            &ops::McpFill {
                name: input.name,
                secrets,
                local_paths: input.local_paths,
            },
        ),
    }
}

fn remove_mcp(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        name: String,
    }
    let input: Args = parse(args)?;
    change(service, args, &ops::McpRemove { name: input.name })
}

fn set_agent_hidden(service: &AppService, args: &Value, hidden: bool) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        agent_id: String,
    }
    let id = parse::<Args>(args)?.agent_id;
    if hidden {
        change(service, args, &ops::HarnessHide { id })
    } else {
        change(service, args, &ops::HarnessUnhide { id })
    }
}

fn get_request(service: &AppService, args: &Value) -> Reply {
    #[derive(Deserialize)]
    struct Args {
        id: String,
    }
    let input: Args = parse(args)?;
    reply(locations(service).and_then(|loc| change_gate::get_request(&loc, &input.id)))
}

// ── 工具定义 ──────────────────────────────────────────────────────────

fn strings(description: &str) -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": description})
}

fn string(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

fn map(description: &str) -> Value {
    json!({
        "type": "object",
        "additionalProperties": {"type": "string"},
        "description": description
    })
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": required}
    })
}

const GATE_NOTE: &str = "第一次调用只返回预览与一次性确认码，不执行；涉及可执行文件、MCP 启动命令或权限的变更只登记申请，必须由用户在桌面工作台批准";

fn mark(tool: &mut Value) {
    let description = tool["description"].as_str().unwrap_or("").to_string();
    tool["description"] = json!(format!("{description}。{GATE_NOTE}"));
    tool["inputSchema"]["properties"]["confirm_code"] =
        string("上一次调用返回的确认码；用户看过预览并明确同意后，用完全相同的参数回传");
}

/// 原有工具里会改动内容的，同样要求确认码。
pub(super) fn mark_existing(tool: &mut Value) {
    if matches!(
        tool["name"].as_str(),
        Some(
            "install_skill"
                | "uninstall_skill"
                | "verify_library_revision"
        )
    ) {
        mark(tool);
    }
}

fn write_tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    let mut definition = tool(name, description, properties, required);
    mark(&mut definition);
    definition
}

/// 带勾选项的分发类工具。
fn pick_tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    let mut properties = properties;
    properties["select"] = strings("额外勾选的预览项 id");
    properties["deselect"] = strings("取消勾选的预览项 id");
    write_tool(name, description, properties, required)
}

pub(super) fn definitions() -> Vec<Value> {
    let skill = || string("资源库 Skill 名称");
    let targets = || strings("Harness 目标");
    let draft_id = || string("草稿 id");
    vec![
        pick_tool(
            "distribute_library_skill",
            "把资源库 Skill 安装、更新到 Harness 或从中移除",
            json!({
                "name": skill(),
                "targets": strings("安装或更新的目标"),
                "removes": strings("移除的目标"),
                "replaces": strings("用资源库内容替换本机修改的目标（先备份）"),
                "choices": map("目标到变体名的选择"),
            }),
            &["name"],
        ),
        pick_tool(
            "distribute_library_links",
            "按 Harness 与分类的关联分发 Skill",
            json!({"targets": strings("Harness 目标；缺省为全部已关联目标")}),
            &[],
        ),
        pick_tool(
            "distribute_library_mcp",
            "把资源库中的 MCP 服务写入 Harness 或从中移除。预览里有 warning 的项会把真实密钥明文写进配置文件，默认不勾选；只有用户明确同意才放进 select",
            json!({
                "targets": strings("写入项，每项为 <服务>=<目标>；目标名见 list_harness_presets 的 mcp.entries，例如 codex、qoder.cli，自定义 Harness 是 custom:<id>"),
                "removes": strings("移除项，每项为 <服务>=<目标>"),
            }),
            &[],
        ),
        pick_tool(
            "distribute_maintenance_skills",
            "安装、升级或移除 Skills Manager 内置的维护 Skill；都不填时预览全部可升级的安装，移除项要在 select 里勾选",
            json!({
                "targets": strings("安装或升级项，每项为 <维护 Skill>=<目标>"),
                "removes": strings("移除项，每项为 <维护 Skill>=<目标>"),
            }),
            &[],
        ),
        pick_tool(
            "update_library_installs",
            "把本机安装更新到推荐版本；固定的安装会跳过",
            json!({"skills": strings("只更新这些 Skill；缺省为全部"), "targets": targets()}),
            &[],
        ),
        pick_tool(
            "pin_library_install",
            "把安装固定在当前或指定修订",
            json!({
                "name": skill(), "targets": targets(),
                "version": string("版本（可选）"), "revision": string("修订（可选）"),
            }),
            &["name", "targets"],
        ),
        pick_tool(
            "unpin_library_install",
            "取消固定，恢复跟随推荐版本",
            json!({"name": skill(), "targets": targets()}),
            &["name", "targets"],
        ),
        pick_tool(
            "rollback_library_install",
            "把安装回退到旧版本并固定",
            json!({
                "name": skill(), "targets": targets(),
                "version": string("版本（可选）"), "revision": string("修订（可选）"),
            }),
            &["name", "targets"],
        ),
        pick_tool(
            "apply_library_upstream",
            "把上游的新内容入库并推进推荐版本",
            json!({"skills": strings("只处理这些 Skill；缺省为全部")}),
            &[],
        ),
        write_tool(
            "add_library_skill",
            "把本机一个文件夹作为新修订入库",
            json!({"source": string("含 SKILL.md 的文件夹"), "skill": string("归入的已有 Skill 名（可选）")}),
            &["source"],
        ),
        write_tool(
            "import_library_skills",
            "从文件夹、ZIP 或 Git 仓库导入 Skill；同名但内容不同的项列入 pending，要先用 compare_library_import 给用户看差异，再带上 decisions",
            json!({
                "source": string("文件夹、ZIP 或 Git 地址"),
                "select": strings("scan_library_import 给出的路径"),
                "decisions": {
                    "type": "array",
                    "description": "同名项的归并方式",
                    "items": {
                        "type": "object",
                        "properties": {
                            "path": string("路径"),
                            "choice": {"type": "string", "enum": ["history", "variant", "separate"]},
                            "name": string("变体名或新 Skill 名（可选）")
                        },
                        "required": ["path", "choice"]
                    }
                },
            }),
            &["source", "select"],
        ),
        tool(
            "create_draft",
            "从资源库修订创建隔离草稿；修改 Skill 内容只能在草稿里进行",
            json!({"revision": string("资源库修订指纹")}),
            &["revision"],
        ),
        tool(
            "import_draft",
            "把本机文件夹复制成隔离草稿，用于新建 Skill；不改动原文件夹",
            json!({"folder": string("含 SKILL.md 的文件夹")}),
            &["folder"],
        ),
        tool(
            "get_draft",
            "只读查看草稿的文件、验证状态与不能入库的原因",
            json!({"id": draft_id()}),
            &["id"],
        ),
        tool(
            "read_draft_file",
            "只读查看草稿里的一个文本文件",
            json!({"id": draft_id(), "path": string("草稿内相对路径")}),
            &["id", "path"],
        ),
        tool(
            "write_draft_file",
            "写入草稿里的一个文本文件；只改草稿，不影响资源库与 Harness",
            json!({
                "id": draft_id(),
                "path": string("草稿内相对路径"),
                "content": string("文件全文"),
            }),
            &["id", "path", "content"],
        ),
        tool(
            "delete_draft_file",
            "删除草稿里的一个文件；只改草稿",
            json!({"id": draft_id(), "path": string("草稿内相对路径")}),
            &["id", "path"],
        ),
        tool(
            "verify_draft",
            "在目标 Harness 中隔离验证草稿；不能自动验证的目标只返回人工验收步骤，结论由用户自己记录",
            json!({"id": draft_id(), "target": string("Harness 目标")}),
            &["id", "target"],
        ),
        write_tool(
            "promote_draft",
            "把通过验证的草稿作为新修订入库",
            json!({
                "id": draft_id(),
                "skill": string("归入的 Skill 名（可选）"),
                "variant": string("变体名（可选）"),
                "targets": strings("新变体适用的 Harness 目标"),
            }),
            &["id"],
        ),
        tool(
            "propose_skill_categories",
            "为未分类的 Skill 提议分类；只登记到待审，由用户采用或忽略，不直接改分类，也不新建分类",
            json!({
                "skill": skill(),
                "categories": strings("提议的分类"),
                "reason": string("理由"),
            }),
            &["skill", "categories"],
        ),
        write_tool(
            "import_library_mcp_servers",
            "把 Harness 中已有的 MCP 服务导入资源库",
            json!({"select": strings("scan_mcp_import 给出的候选 id"), "renames": map("候选 id 到新名称")}),
            &["select"],
        ),
        write_tool(
            "add_library_mcp_servers",
            "用 mcpServers JSON 向资源库添加 MCP 服务",
            json!({"config": {"description": "mcpServers JSON（文本或对象）"}}),
            &["config"],
        ),
        write_tool(
            "fill_library_mcp_server",
            "填写 MCP 服务在本机的密钥与路径；密钥只能通过环境变量名提供，不要把密钥写进参数",
            json!({
                "name": string("MCP 服务名"),
                "secret_envs": map("密钥字段到环境变量名"),
                "local_paths": map("本机路径字段到值"),
            }),
            &["name"],
        ),
        write_tool(
            "remove_library_mcp_server",
            "从资源库删除 MCP 服务；不改动已写入 Harness 的配置",
            json!({"name": string("MCP 服务名")}),
            &["name"],
        ),
        write_tool(
            "hide_agent",
            "隐藏一个 Harness：不再列出，也不参与安装与同步；文件、配置和安装记录都保留",
            json!({"agent_id": string("list_agents 给出的 Agent ID")}),
            &["agent_id"],
        ),
        write_tool(
            "unhide_agent",
            "恢复显示已隐藏的 Harness",
            json!({"agent_id": string("list_agents 加 include_hidden 给出的 Agent ID")}),
            &["agent_id"],
        ),
        tool(
            "list_change_requests",
            "只读列出需要用户在桌面工作台批准的申请",
            json!({"pending_only": {"type": "boolean", "description": "只列待批准的"}}),
            &[],
        ),
        tool(
            "get_change_request",
            "只读查看一个申请的状态与结果",
            json!({"id": string("申请编号")}),
            &["id"],
        ),
    ]
}

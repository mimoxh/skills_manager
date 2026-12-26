//! 旧命令 `install` / `uninstall` 与旧 MCP 工具 `install_skill` / `uninstall_skill`。
//!
//! 名字保留给已有的脚本，但它们自己不写任何内容：只把参数换成新版入库或统一分发的操作，
//! 预览、确认、批准与本机修改保护都由新版操作负责。对应不上时拒绝，并说明新版怎么做。

use crate::{
    change_gate::Ctx,
    error::{AppError, AppResult},
    library_install::{install_records, local_harnesses, record_covers, InstallRecord},
    maintenance::{Choice, Distribute, LibraryImport},
    util::normalize_title,
};
use std::{collections::BTreeSet, path::Path};

/// 旧入口自己的写操作停用后，升级前登记的申请也不再执行。
pub(crate) const LEGACY_SKILL_WRITE_RETIRED_MESSAGE: &str = "旧版直接写入 Harness 的安装与卸载已停用，未做任何改动。请重新发起：用 library-import 入库，再用 library-distribute 预览并安装或移除（MCP 工具 import_library_skills、distribute_library_skill；桌面：Skills 页）。";

pub(crate) enum Install {
    Import(LibraryImport),
    Distribute(Distribute),
}

fn refuse<T>(reason: impl std::fmt::Display) -> AppResult<T> {
    Err(AppError::Message(format!("{reason}；未做任何改动")))
}

/// 旧命令还接受 `owner/repo` 简写；新版导入只认完整地址。
fn full_source(source: &str) -> String {
    let source = source.trim();
    let shorthand = !Path::new(source).exists()
        && !source.contains([':', '\\', '@'])
        && !source.starts_with(['.', '/', '-'])
        && crate::remote_source::parse_git_url(source).is_ok();
    if shorthand {
        format!("https://github.com/{source}")
    } else {
        source.to_string()
    }
}

/// 不带目标时入库；带目标时把资源库里同一份内容分发到这些 Harness。
/// `only` 是旧 MCP 工具在多技能来源里指定的名称。
pub(crate) fn install(
    ctx: &Ctx,
    source: &str,
    targets: &[String],
    only: Option<&str>,
) -> AppResult<Install> {
    // 目标写错时不必先去拉取来源。
    let targets = targets
        .iter()
        .map(|id| install_target(ctx, id))
        .collect::<AppResult<Vec<_>>>()?;
    let source = full_source(source);
    let found = crate::library_import::identify_source(ctx.loc, &source)?;
    let listed = found
        .iter()
        .map(|skill| skill.name.as_str())
        .collect::<Vec<_>>()
        .join("、");
    let chosen: Vec<_> = found
        .iter()
        .filter(|skill| {
            only.is_none_or(|name| {
                [&skill.name, &skill.path, &skill.folder].contains(&&name.to_string())
            })
        })
        .collect();
    if chosen.is_empty() {
        return refuse(format!(
            "来源里没有名为「{}」的技能，可选：{listed}",
            only.unwrap_or_default()
        ));
    }
    if let Some(skill) = chosen
        .iter()
        .find(|skill| skill.existing_skill.is_some() && !skill.in_library)
    {
        return refuse(format!(
            "资源库已有同名但内容不同的 Skill「{}」，旧命令不会替你覆盖或改名。请用 library-compare 查看差异，再用 library-import --decide {}=<history|variant|separate> 入库（MCP 工具 compare_library_import、import_library_skills）",
            skill.existing_skill.as_deref().unwrap_or_default(),
            skill.path
        ));
    }
    if targets.is_empty() {
        return Ok(Install::Import(LibraryImport {
            source,
            selected: chosen.iter().map(|skill| skill.path.clone()).collect(),
            decisions: Vec::new(),
        }));
    }
    let [skill] = chosen[..] else {
        return refuse(format!(
            "来源含多个技能（{listed}），不能确定要安装哪一个；请逐个用 library-distribute <Skill> --target <目标> 安装（MCP 工具 distribute_library_skill）"
        ));
    };
    let Some(name) = skill.existing_skill.clone() else {
        return refuse(format!(
            "「{}」还没有入库。请先不带目标运行一次，把它加入资源库，再用 library-verify 验证，然后重新运行本命令",
            skill.name
        ));
    };

    let mut op = distribute(name, targets, Vec::new());
    let preview = op.preview(ctx)?;
    let mut blocked = Vec::new();
    for item in preview
        .items
        .iter()
        .filter(|item| item.action != "register")
    {
        let install = &item.install;
        if install
            .revision
            .as_ref()
            .is_some_and(|revision| revision != &skill.revision)
        {
            return refuse(format!(
                "{} 会装上资源库推荐的「{}」{} {}，不是这个来源的内容。请用 library-recommend 改选推荐版本，或直接用 library-distribute 安装推荐版本",
                install.target_name,
                preview.skill,
                install.variant.as_deref().unwrap_or_default(),
                install.version.as_deref().unwrap_or_default()
            ));
        }
        if !item.selectable && item.action != "keep" {
            blocked.push(format!(
                "{}：{}",
                install.target_name,
                install.reason.as_deref().unwrap_or("不能安装")
            ));
        }
    }
    if !blocked.is_empty() {
        return refuse(blocked.join("；"));
    }
    if preview.items.iter().any(|item| item.default_selected) {
        op.choice.preview_id = Some(preview.preview_id);
    }
    Ok(Install::Distribute(op))
}

/// 移除本程序安装的副本。`targets` 为 `None` 表示没有指明位置，此时不碰已隐藏的 Harness；找不到这个技能时返回 `None`。
pub(crate) fn uninstall(
    ctx: &Ctx,
    skill: &str,
    targets: Option<&[String]>,
    all: bool,
) -> AppResult<Option<Distribute>> {
    let key = normalize_title(skill);
    let hidden = crate::store::read_hidden_agent_ids(&ctx.loc.data_dir);
    let records: Vec<InstallRecord> = install_records(ctx.loc)?
        .into_iter()
        .filter(|record| normalize_title(&record.skill) == key)
        .filter(|record| targets.is_some() || !hidden.contains(&record.agent_id))
        .collect();
    let chosen: Vec<&InstallRecord> = match targets {
        Some(ids) => ids
            .iter()
            .map(|id| managed_record(ctx, &records, skill, id))
            .collect::<AppResult<_>>()?,
        None => {
            let copies = ctx
                .with_service(|service| service.scan_agent_skills())?
                .into_iter()
                .find(|found| normalize_title(&found.title) == key)
                .map(|found| found.copies)
                .unwrap_or_default();
            let (hub, others): (Vec<_>, Vec<_>) = copies
                .iter()
                .partition(|copy| copy.agent_id.starts_with("universal:"));
            if records.is_empty() && copies.is_empty() {
                return Ok(None);
            }
            let foreign: BTreeSet<&str> = others
                .iter()
                .filter(|copy| {
                    !records
                        .iter()
                        .any(|record| record.agent_id == copy.agent_id)
                })
                .map(|copy| copy.agent_name.as_str())
                .collect();
            if !foreign.is_empty() {
                return refuse(format!(
                    "{} 里的「{skill}」不是本程序安装的，不能确定要不要删。请用 --target <Agent ID> 只选本程序安装的位置；其余的可用 harness-takeover 接管并登记后再卸载，或自行删除",
                    foreign.into_iter().collect::<Vec<_>>().join("、")
                ));
            }
            if !hub.is_empty() && (all || records.is_empty()) {
                return refuse(hub_refusal());
            }
            records.iter().collect()
        }
    };
    let names: BTreeSet<&str> = chosen.iter().map(|record| record.skill.as_str()).collect();
    let Some(name) = names.first() else {
        return Ok(None);
    };
    if names.len() > 1 {
        return refuse(format!(
            "「{skill}」对应资源库里的多个 Skill：{}。请用 library-distribute <Skill> --remove <目标> 指明",
            names.iter().copied().collect::<Vec<_>>().join("、")
        ));
    }
    let removes = chosen
        .iter()
        .map(|record| single_target(ctx, &record.agent_id))
        .collect::<AppResult<Vec<_>>>()?;
    let mut op = distribute(name.to_string(), Vec::new(), removes);
    let preview = op.preview(ctx)?;
    for item in preview
        .items
        .iter()
        .filter(|item| item.action != "register")
    {
        if !item.selectable {
            return refuse(format!(
                "{}：{}",
                item.install.target_name,
                item.install.reason.as_deref().unwrap_or("不能移除")
            ));
        }
        op.choice.select.push(item.id.clone());
    }
    op.choice.preview_id = Some(preview.preview_id);
    Ok(Some(op))
}

fn distribute(skill: String, targets: Vec<String>, removes: Vec<String>) -> Distribute {
    Distribute {
        skill,
        targets,
        removes,
        replaces: Vec::new(),
        choices: Vec::new(),
        choice: Choice {
            preview_id: None,
            looking: false,
            select: Vec::new(),
            deselect: Vec::new(),
        },
    }
}

fn hub_refusal() -> &'static str {
    "旧中枢里的原件不再由本程序写入或删除。只入库请不要指定目标；要从资源库删除用 library-delete，旧中枢目录可自行处理"
}

fn unknown_agent<T>(ctx: &Ctx, id: &str) -> AppResult<T> {
    if crate::store::read_hidden_agent_ids(&ctx.loc.data_dir).contains(id) {
        return refuse(format!(
            "Agent「{id}」已隐藏，不参与安装与卸载；先在 Harness 页恢复显示，或运行 unhide-agent \"{id}\""
        ));
    }
    refuse(format!(
        "找不到 Agent「{id}」，请用 list-agents 查看可用的 ID"
    ))
}

fn install_target(ctx: &Ctx, id: &str) -> AppResult<String> {
    if id.starts_with("universal") {
        return refuse(hub_refusal());
    }
    single_target(ctx, id)
}

/// 旧 Agent ID 对应的新版分发目标；同一种 Harness 有多个目录时新版目标分不清是哪一个。
fn single_target(ctx: &Ctx, id: &str) -> AppResult<String> {
    let harnesses = local_harnesses(ctx.loc);
    let Some(harness) = harnesses.iter().find(|harness| harness.agent_id == id) else {
        return unknown_agent(ctx, id);
    };
    if harnesses
        .iter()
        .filter(|other| other.target == harness.target)
        .count()
        > 1
    {
        return refuse(format!(
            "本机有多个 {} 目录，不能确定是哪一个；请在桌面的分发预览里选择",
            harness.target_name
        ));
    }
    Ok(harness.target.clone())
}

fn managed_record<'a>(
    ctx: &Ctx,
    records: &'a [InstallRecord],
    skill: &str,
    id: &str,
) -> AppResult<&'a InstallRecord> {
    if id.starts_with("universal") {
        return refuse(hub_refusal());
    }
    let harnesses = local_harnesses(ctx.loc);
    let target = harnesses
        .iter()
        .find(|harness| harness.agent_id == id)
        .map(|harness| harness.target.as_str());
    // 它自己目录里的优先；没有时看它读取的共享目录。
    if let Some(record) = records
        .iter()
        .find(|record| record.agent_id == id)
        .or_else(|| {
            records.iter().find(|record| {
                target.is_some_and(|target| record_covers(&harnesses, record, target))
            })
        })
    {
        return Ok(record);
    }
    let agents = ctx.with_service(|service| service.list_agents())?;
    match agents.into_iter().find(|agent| agent.id == id) {
        None => unknown_agent(ctx, id),
        Some(agent) => refuse(format!(
            "{} 里没有由本程序安装的「{skill}」，不会删除其他来源的内容。可用 harness-takeover 接管并登记后再卸载，或自行删除",
            agent.name
        )),
    }
}

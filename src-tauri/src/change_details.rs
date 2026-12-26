//! 待批准申请给人看的部分：一句话摘要，以及导入会带来的权限声明与文件变化。
//!
//! 只读、只描述，不参与批准判定：判定仍由 `change_gate` 按可执行文件和权限声明的原值计算。

use crate::{
    error::AppResult,
    legacy_migration::LegacyLocations,
    library::{LibrarySkill, LibraryVariant},
    library_install::revision_content_dir,
    library_sync_scan::mask_secrets,
    variant_verification::{executable_files, permission_metadata, scan_content_files},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// 清单只为人工核对；超出的部分用总数说明。
const FILE_LIMIT: usize = 300;
const SUMMARY_LIMIT: usize = 160;

pub(crate) struct Incoming<'a> {
    pub skill: &'a str,
    pub variant: &'a str,
    pub version: &'a str,
    pub new_skill: bool,
}

/// 一个新修订与它要接替的内容的对照。`old` 为空表示资源库里还没有这个 Skill。
pub(crate) fn content_change(
    incoming: &Incoming,
    old: Option<&Path>,
    new: &Path,
) -> AppResult<Value> {
    let old = old.filter(|dir| dir.is_dir());
    let index = |dir: &Path| -> AppResult<BTreeMap<String, (String, u64)>> {
        Ok(scan_content_files(&crate::hash::resolve_dir_source(dir))?
            .into_iter()
            .map(|file| (file.path, (file.sha256, file.size)))
            .collect())
    };
    let runnable = |dir: &Path| -> AppResult<BTreeSet<String>> {
        Ok(executable_files(dir)?
            .into_iter()
            .map(|(path, _)| path)
            .collect())
    };
    let before = old.map(index).transpose()?.unwrap_or_default();
    let after = index(new)?;
    let mut executables = runnable(new)?;
    if let Some(old) = old {
        executables.extend(runnable(old)?);
    }
    let paths: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let files: Vec<Value> = paths
        .iter()
        .take(FILE_LIMIT)
        .map(|path| {
            let (was, now) = (before.get(*path), after.get(*path));
            let change = match (was, now) {
                (None, _) => "added",
                (_, None) => "removed",
                (Some(was), Some(now)) if was.0 == now.0 => "unchanged",
                _ => "modified",
            };
            json!({
                "path": path,
                "change": change,
                "executable": executables.contains(*path),
                "size": now.or(was).map(|(_, size)| size),
            })
        })
        .collect();
    Ok(json!({
        "skill": incoming.skill,
        "variant": incoming.variant,
        "version": incoming.version,
        "newSkill": incoming.new_skill,
        "permissions": {
            "before": old.map(permission_metadata).map(masked_permissions).unwrap_or(Value::Null),
            "after": masked_permissions(permission_metadata(new)),
        },
        "files": files,
        "fileCount": paths.len(),
    }))
}

/// 影子资源库里每个新修订各给一份对照；改前内容取同一变体正在推荐的修订。
pub(crate) fn library_changes(
    shadow: &LegacyLocations,
    real: &LegacyLocations,
    new_revisions: &BTreeSet<String>,
) -> AppResult<Vec<Value>> {
    if new_revisions.is_empty() {
        return Ok(Vec::new());
    }
    let is_new = |revision: &str| {
        new_revisions.contains(revision.strip_prefix("sha256:").unwrap_or(revision))
    };
    let mut changes = Vec::new();
    for skill in &crate::library_revisions::read_index(shadow)?.skills {
        for variant in &skill.variants {
            for version in &variant.versions {
                for revision in version
                    .revisions
                    .iter()
                    .filter(|revision| is_new(&revision.revision))
                {
                    let previous = previous_revision(skill, variant, &is_new);
                    let old = previous
                        .as_deref()
                        .map(|previous| revision_content_dir(real, previous));
                    changes.push(content_change(
                        &Incoming {
                            skill: &skill.name,
                            variant: &variant.name,
                            version: &version.version,
                            new_skill: previous.is_none(),
                        },
                        old.as_deref(),
                        &revision_content_dir(shadow, &revision.revision),
                    )?);
                }
            }
        }
    }
    Ok(changes)
}

/// 先看同一变体，新变体再看通用变体，最后看其他变体。
fn previous_revision(
    skill: &LibrarySkill,
    variant: &LibraryVariant,
    is_new: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let general = skill
        .variants
        .iter()
        .filter(|entry| entry.name == "general");
    std::iter::once(variant)
        .chain(general)
        .chain(&skill.variants)
        .find_map(|variant| {
            crate::library_recommend::effective_recommendation(variant)
                .map(|entry| entry.revision)
                .filter(|revision| !is_new(revision))
                .or_else(|| {
                    variant
                        .versions
                        .iter()
                        .flat_map(|version| &version.revisions)
                        .filter(|revision| !is_new(&revision.revision))
                        .max_by(|a, b| a.imported_at.cmp(&b.imported_at))
                        .map(|revision| revision.revision.clone())
                })
        })
}

/// 权限声明原样给出；`hooks` 之类可能写着命令，像密钥的片段换成占位。
fn masked_permissions(value: Value) -> Value {
    fn walk(value: &mut Value, mark: &str) {
        match value {
            Value::String(text) => *text = mask_secrets(text, mark),
            Value::Array(items) => items.iter_mut().for_each(|item| walk(item, mark)),
            Value::Object(map) => map.values_mut().for_each(|item| walk(item, mark)),
            _ => {}
        }
    }
    let mut value = value;
    for (key, item) in value.as_object_mut().into_iter().flatten() {
        walk(item, &format!("<hidden:{key}>"));
    }
    value
}

/// 一句话说清这次要做什么。只用名称和版本，不带启动参数、来源地址或任何值。
pub(crate) fn summary(operation: &str, title: &str, reasons: &[String], preview: &Value) -> String {
    let text = describe(operation, reasons, preview).unwrap_or_else(|| title.to_string());
    let text = mask_secrets(&text, "<hidden>");
    if text.chars().count() <= SUMMARY_LIMIT {
        return text;
    }
    text.chars().take(SUMMARY_LIMIT).collect::<String>() + "…"
}

fn describe(operation: &str, reasons: &[String], preview: &Value) -> Option<String> {
    let list = |key: &str| {
        preview[key]
            .as_array()
            .filter(|items| !items.is_empty())
            .cloned()
    };
    if let Some(changes) = list("contentChanges") {
        let labels = changes
            .iter()
            .map(|change| format!("{} {}", word(change, "skill"), word(change, "version")));
        return Some(format!(
            "把 {} 加入资源库{}",
            join(labels.collect()),
            consequences(reasons)
        ));
    }
    if let Some(servers) = list("mcpServers") {
        let named = |keep: &dyn Fn(&Value) -> bool| -> Vec<String> {
            servers
                .iter()
                .filter(|server| keep(server))
                .map(|server| format!("「{}」", word(server, "name")))
                .collect()
        };
        return sentence(&[
            (
                "把 MCP 服务",
                named(&|server| server["before"].is_null()),
                "加入资源库",
            ),
            (
                "修改资源库里 MCP 服务",
                named(&|server| !server["before"].is_null() && !server["after"].is_null()),
                "的启动配置",
            ),
            (
                "从资源库删除 MCP 服务",
                named(&|server| server["after"].is_null()),
                "",
            ),
        ]);
    }
    if operation == "library-mcp-restore" {
        return Some(format!(
            "把 {} 恢复到 {} 的内容",
            word(preview, "configPath"),
            word(preview, "createdAt")
        ));
    }
    if operation == "library-revision-restore" {
        return Some(format!(
            "把 {} {} 恢复成入库时的内容{}",
            word(preview, "skill"),
            word(preview, "version"),
            consequences(reasons)
        ));
    }
    let selected: Vec<&str> = preview["selected"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let items: Vec<Value> = list("items")?
        .into_iter()
        .filter(|item| selected.contains(&word(item, "id")))
        .collect();
    let mcp = operation == "library-mcp-distribute";
    // 同一个动作、同一个工具的项合成一句。
    let mut groups: Vec<(String, String, Vec<String>)> = Vec::new();
    for item in &items {
        let name = if mcp {
            format!("「{}」", word(item, "server"))
        } else {
            let id = word(item, "id");
            let skill = item["skill"].as_str();
            skill
                .or_else(|| id.rsplit_once('@').map(|(name, _)| name))
                .unwrap_or(id)
                .to_string()
        };
        let target = item["targetName"].as_str().unwrap_or(word(item, "target"));
        let action = word(item, "action");
        match groups
            .iter_mut()
            .find(|group| group.0 == action && group.1 == target)
        {
            Some(group) => group.2.push(name),
            None => groups.push((action.to_string(), target.to_string(), vec![name])),
        }
    }
    let parts: Vec<String> = groups
        .into_iter()
        .map(|(action, target, names)| {
            let names = join(names);
            match (action.as_str(), mcp) {
                ("install", true) => format!("把 MCP 服务{names}写入 {target}"),
                ("update", true) => format!("更新 {target} 里 MCP 服务{names}的启动配置"),
                ("remove", true) => format!("从 {target} 移除 MCP 服务{names}"),
                (_, true) => format!("处理 {target} 里的 MCP 服务{names}"),
                ("install", _) => format!("在 {target} 安装 {names}"),
                ("update", _) => format!("更新 {target} 里的 {names}"),
                ("remove", _) => format!("从 {target} 移除 {names}"),
                ("replace", _) => format!("用自带或资源库内容替换 {target} 里的 {names}"),
                ("rollback", _) => format!("把 {target} 里的 {names} 换成指定版本"),
                ("register", _) => format!("登记 {target} 里已有的 {names}"),
                _ => format!("处理 {target} 里的 {names}"),
            }
        })
        .collect();
    let tail = if !mcp {
        consequences(reasons)
    } else if reasons.iter().any(|reason| reason.contains("会明文写入")) {
        "，密钥会明文写进配置文件".to_string()
    } else {
        String::new()
    };
    (!parts.is_empty()).then(|| parts.join("；") + &tail)
}

fn word<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn sentence(parts: &[(&str, Vec<String>, &str)]) -> Option<String> {
    let parts: Vec<String> = parts
        .iter()
        .filter(|(_, names, _)| !names.is_empty())
        .map(|(head, names, tail)| format!("{head}{}{tail}", join(names.clone())))
        .collect();
    (!parts.is_empty()).then(|| parts.join("；"))
}

fn join(names: Vec<String>) -> String {
    const SHOWN: usize = 3;
    if names.len() <= SHOWN {
        return names.join("、");
    }
    format!("{} 等 {} 个", names[..SHOWN].join("、"), names.len())
}

/// 需要本人批准的原因里，影响最大的两类放进摘要。
fn consequences(reasons: &[String]) -> String {
    let about = |mark: &str| reasons.iter().any(|reason| reason.contains(mark));
    match (about("可执行文件变化"), about("权限声明变化")) {
        (true, true) => "，会带来脚本变化和权限变化".to_string(),
        (true, false) => "，会带来脚本变化".to_string(),
        (false, true) => "，会带来权限变化".to_string(),
        (false, false) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_name_what_changes_and_never_repeat_values() {
        let secret = "sk-synthetic-1234567890abcdefghij";
        let preview = json!({
            "selected": ["fs@codex", "old@codex"],
            "items": [
                {"id": "fs@codex", "server": "fs", "targetName": "Codex", "action": "update",
                 "launch": {"after": {"args": ["--key", secret]}}},
                {"id": "old@codex", "server": "old", "targetName": "Codex", "action": "remove"},
                {"id": "skip@trae", "server": "skip", "targetName": "Trae", "action": "install"},
            ],
        });
        assert_eq!(
            summary("library-mcp-distribute", "标题", &[], &preview),
            "更新 Codex 里 MCP 服务「fs」的启动配置；从 Codex 移除 MCP 服务「old」"
        );

        let reasons = ["Trae 的配置文件会明文写入 MCP 服务「fs」的 env.K".to_string()];
        let shown = summary("library-mcp-distribute", "标题", &reasons, &preview);
        assert!(shown.ends_with("移除 MCP 服务「old」，密钥会明文写进配置文件"), "{shown}");
        let preview = json!({"configPath": "/h/.claude.json", "createdAt": "2026-12-26T10:00:00.000Z"});
        assert_eq!(
            summary("library-mcp-restore", "标题", &[], &preview),
            "把 /h/.claude.json 恢复到 2026-12-26T10:00:00.000Z 的内容"
        );

        let reasons = ["Skill 涉及可执行文件变化：run.sh".to_string()];
        let items = ["a", "b", "c", "d"].map(|name| {
            json!({"id": format!("{name}@cursor"), "targetName": "Cursor", "action": "install"})
        });
        let preview = json!({
            "selected": ["a@cursor", "b@cursor", "c@cursor", "d@cursor"],
            "items": items,
        });
        assert_eq!(
            summary("library-distribute", "标题", &reasons, &preview),
            "在 Cursor 安装 a、b、c 等 4 个，会带来脚本变化"
        );

        // 推不出来时用标题，但标题里的来源地址可能带着凭据。
        let title = "从 https://me:hunter2pass@example.invalid/repo 导入 1 项到资源库";
        let shown = summary("library-import", title, &[], &json!({}));
        assert!(!shown.contains("hunter2pass"), "{shown}");
        assert!(shown.contains("导入 1 项"), "{shown}");
        let long = summary("x", &"长".repeat(400), &[], &Value::Null);
        assert_eq!(long.chars().count(), SUMMARY_LIMIT + 1);
    }

    #[test]
    fn permission_values_keep_their_shape_and_lose_secrets() {
        let secret = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
        let shown = masked_permissions(json!({
            "allowed-tools": "Read, Bash(git:*)",
            "hooks": [{"command": format!("GITHUB_TOKEN={secret} ./x.sh")}],
        }));
        assert_eq!(shown["allowed-tools"], "Read, Bash(git:*)");
        let hook = shown["hooks"][0]["command"].as_str().unwrap();
        assert!(
            !hook.contains(secret) && hook.contains("<hidden:hooks>"),
            "{hook}"
        );
        assert!(hook.ends_with("./x.sh"), "{hook}");
    }
}

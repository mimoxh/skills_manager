//! 工单 #22：Harness ↔ 分类持续关联与关联分发建议。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{check_isolation_containment, library_initialized, LegacyLocations},
    library_install::{hidden_targets, install_records, local_harnesses, target_display_name},
    library_revisions::read_index,
    local_copies::Check,
    variant_verification::canonical_target,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

pub struct LinkDistributionRequest {
    pub targets: Vec<String>,
    pub preview_id: Option<String>,
    pub select: Vec<String>,
    pub deselect: Vec<String>,
}

fn path(loc: &LegacyLocations) -> PathBuf {
    loc.data_dir.join("harness-tags.json")
}

fn uninitialized_error() -> AppError {
    AppError::Message(
        "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
    )
}

fn empty_store() -> serde_json::Value {
    serde_json::json!({"formatVersion": 1, "harnessTags": []})
}

fn read_store(loc: &LegacyLocations) -> AppResult<serde_json::Value> {
    match fs::read_to_string(path(loc)) {
        Ok(text) => {
            let value: serde_json::Value = serde_json::from_str(&text)
                .map_err(|error| AppError::Message(format!("Harness 关联记录无法解析：{error}")))?;
            if !value.is_object() || !value["harnessTags"].is_array() {
                return Err(AppError::Message(
                    "Harness 关联记录格式无效：缺少 harnessTags 数组".to_string(),
                ));
            }
            Ok(value)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(empty_store()),
        Err(error) => Err(AppError::Message(format!(
            "Harness 关联记录不可读：{error}"
        ))),
    }
}

fn write_store(loc: &LegacyLocations, value: &serde_json::Value) -> AppResult<()> {
    check_isolation_containment(loc)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let temporary = loc
        .data_dir
        .join(format!(".harness-tags.json.tmp-{}", &id[..8]));
    let result = fs::write(&temporary, serde_json::to_vec_pretty(value)?)
        .and_then(|()| fs::rename(&temporary, path(loc)));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(Into::into)
}

fn normalize(value: &str) -> String {
    crate::util::normalize_title(value)
}

fn sorted_unique(values: Vec<String>) -> Vec<String> {
    let mut by_normalized: BTreeMap<String, String> = BTreeMap::new();
    for value in values {
        by_normalized.entry(normalize(&value)).or_insert(value);
    }
    let mut out: Vec<String> = by_normalized.into_values().collect();
    out.sort();
    out
}

fn string_list(entry: &serde_json::Value, key: &str) -> Vec<String> {
    entry[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect()
}

fn available_categories(loc: &LegacyLocations) -> AppResult<Vec<String>> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    Ok(crate::library_categories::list_categories(loc)?
        .categories
        .into_iter()
        .map(|category| category.name)
        .collect())
}

fn resolve_categories(loc: &LegacyLocations, categories: &[String]) -> AppResult<Vec<String>> {
    let available = available_categories(loc)?;
    let mut resolved = Vec::new();
    for category in categories {
        let wanted = normalize(category.trim());
        let Some(stored) = available.iter().find(|name| normalize(name) == wanted) else {
            return Err(AppError::Message(format!(
                "没有名为「{}」的分类；可用分类：{}",
                category.trim(),
                available.join("、")
            )));
        };
        resolved.push(stored.clone());
    }
    Ok(sorted_unique(resolved))
}

fn find_entry_mut<'a>(
    store: &'a mut serde_json::Value,
    target: &str,
) -> Option<&'a mut serde_json::Value> {
    store["harnessTags"]
        .as_array_mut()?
        .iter_mut()
        .find(|entry| entry["harness"].as_str() == Some(target))
}

fn ensure_entry<'a>(store: &'a mut serde_json::Value, target: &str) -> &'a mut serde_json::Value {
    if find_entry_mut(store, target).is_none() {
        let entry = serde_json::json!({
            "harness": target,
            "tags": [],
            "localOnly": true,
            "linkedCategories": [],
            "linkedInstalls": [],
            "keptInstalls": [],
        });
        store["harnessTags"]
            .as_array_mut()
            .expect("read_store 已校验 harnessTags")
            .push(entry);
    }
    find_entry_mut(store, target).expect("刚创建的条目")
}

fn set_string_list(entry: &mut serde_json::Value, key: &str, values: Vec<String>) {
    entry[key] = serde_json::json!(values);
}

fn link_entry(store: &serde_json::Value, target: &str) -> Option<serde_json::Value> {
    store["harnessTags"]
        .as_array()?
        .iter()
        .find_map(|entry| (entry["harness"].as_str() == Some(target)).then(|| entry.clone()))
}

/// 增加持续分类关联；只写 data/harness-tags.json，保留其他条目与未知字段。
pub fn link_categories(
    loc: &LegacyLocations,
    target: &str,
    categories: &[String],
) -> AppResult<serde_json::Value> {
    let target = canonical_target(loc, target)?;
    let resolved = resolve_categories(loc, categories)?;
    if resolved.is_empty() {
        return Err(AppError::Message(
            "用法: skills-manager harness-category-link <目标> <分类>... [--json]".to_string(),
        ));
    }
    let mut store = read_store(loc)?;
    {
        let entry = ensure_entry(&mut store, &target);
        let mut linked = string_list(entry, "linkedCategories");
        linked.extend(resolved);
        set_string_list(entry, "linkedCategories", sorted_unique(linked));
        if entry.get("tags").is_none() {
            entry["tags"] = serde_json::json!([]);
        }
        if entry.get("localOnly").is_none() {
            entry["localOnly"] = serde_json::json!(true);
        }
        if entry.get("linkedInstalls").is_none() {
            entry["linkedInstalls"] = serde_json::json!([]);
        }
        if entry.get("keptInstalls").is_none() {
            entry["keptInstalls"] = serde_json::json!([]);
        }
    }
    write_store(loc, &store)?;
    Ok(link_entry(&store, &target).expect("刚写入的关联条目"))
}

/// 移除持续分类关联；未关联的分类视为无操作，未知目标或分类仍拒绝且零写入。
pub fn unlink_categories(
    loc: &LegacyLocations,
    target: &str,
    categories: &[String],
) -> AppResult<serde_json::Value> {
    let target = canonical_target(loc, target)?;
    let resolved = resolve_categories(loc, categories)?;
    if resolved.is_empty() {
        return Err(AppError::Message(
            "用法: skills-manager harness-category-unlink <目标> <分类>... [--json]".to_string(),
        ));
    }
    let mut store = read_store(loc)?;
    {
        let entry = ensure_entry(&mut store, &target);
        let removing: Vec<String> = resolved.iter().map(|name| normalize(name)).collect();
        let linked = string_list(entry, "linkedCategories")
            .into_iter()
            .filter(|name| !removing.contains(&normalize(name)))
            .collect();
        set_string_list(entry, "linkedCategories", sorted_unique(linked));
    }
    write_store(loc, &store)?;
    Ok(link_entry(&store, &target).expect("刚写入的关联条目"))
}

/// 手动保留某个已安装 Skill；只写 data/harness-tags.json 的 keptInstalls。
pub fn keep_install(
    loc: &LegacyLocations,
    skill: &str,
    target: &str,
) -> AppResult<serde_json::Value> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let target = canonical_target(loc, target)?;
    let records = install_records(loc)?;
    let harnesses = local_harnesses(loc);
    let Some(record) = records.iter().find(|record| {
        normalize(&record.skill) == normalize(skill)
            && crate::library_install::record_covers(&harnesses, record, &target)
    }) else {
        return Err(AppError::Message(format!(
            "{skill} 未安装到 {target}，无法手动保留"
        )));
    };
    let skill_name = record.skill.clone();
    let mut store = read_store(loc)?;
    {
        let entry = ensure_entry(&mut store, &target);
        let mut kept = string_list(entry, "keptInstalls");
        if !kept
            .iter()
            .any(|name| normalize(name) == normalize(&skill_name))
        {
            kept.push(skill_name);
            set_string_list(entry, "keptInstalls", sorted_unique(kept));
        }
    }
    write_store(loc, &store)?;
    Ok(link_entry(&store, &target).expect("刚写入的关联条目"))
}

/// 取消手动保留；未保留视为无操作，只写 data/harness-tags.json。
pub fn unkeep_install(
    loc: &LegacyLocations,
    skill: &str,
    target: &str,
) -> AppResult<serde_json::Value> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let target = canonical_target(loc, target)?;
    let mut store = read_store(loc)?;
    {
        let entry = ensure_entry(&mut store, &target);
        let wanted = normalize(skill);
        let kept: Vec<String> = string_list(entry, "keptInstalls")
            .into_iter()
            .filter(|name| normalize(name) != wanted)
            .collect();
        set_string_list(entry, "keptInstalls", sorted_unique(kept));
    }
    write_store(loc, &store)?;
    Ok(link_entry(&store, &target).expect("刚写入的关联条目"))
}

/// 分类重命名后同步改写 linkedCategories；只写 data/harness-tags.json，文件缺失或无匹配时无操作。
pub(crate) fn rename_linked_category(loc: &LegacyLocations, from: &str, to: &str) -> AppResult<()> {
    if !path(loc).exists() {
        return Ok(());
    }
    let mut store = read_store(loc)?;
    let wanted = normalize(from);
    let mut changed = false;
    if let Some(entries) = store["harnessTags"].as_array_mut() {
        for entry in entries {
            let linked = string_list(entry, "linkedCategories");
            if !linked.iter().any(|name| normalize(name) == wanted) {
                continue;
            }
            let rewritten: Vec<String> = linked
                .into_iter()
                .map(|name| {
                    if normalize(&name) == wanted {
                        to.to_string()
                    } else {
                        name
                    }
                })
                .collect();
            set_string_list(entry, "linkedCategories", sorted_unique(rewritten));
            changed = true;
        }
    }
    if changed {
        write_store(loc, &store)?;
    }
    Ok(())
}

fn target_name(loc: &LegacyLocations, target: &str) -> String {
    local_harnesses(loc)
        .into_iter()
        .find(|harness| harness.target == target)
        .map(|harness| harness.target_name)
        .unwrap_or_else(|| target_display_name(target))
}

fn category_exists(categories: &[String], name: &str) -> bool {
    let wanted = normalize(name);
    categories
        .iter()
        .any(|category| normalize(category) == wanted)
}

fn link_view(
    loc: &LegacyLocations,
    entry: &serde_json::Value,
    available: &[String],
) -> Option<serde_json::Value> {
    let target = entry["harness"].as_str()?;
    if canonical_target(loc, target).ok().as_deref() != Some(target) {
        return None;
    }
    let categories = string_list(entry, "linkedCategories")
        .into_iter()
        .map(|name| {
            serde_json::json!({
                "name": name,
                "exists": category_exists(available, &name),
            })
        })
        .collect::<Vec<_>>();
    Some(serde_json::json!({
        "target": target,
        "targetName": target_name(loc, target),
        "categories": categories,
        "linkedInstalls": sorted_unique(string_list(entry, "linkedInstalls")),
        "keptInstalls": sorted_unique(string_list(entry, "keptInstalls")),
    }))
}

/// 只读列出规范目标上的持续关联；没有点名目标时不含已隐藏的 Harness。旧版 Agent 键条目保留在文件中但不作为关联目标解释。
pub fn list_links(loc: &LegacyLocations, target: Option<&str>) -> AppResult<serde_json::Value> {
    let target = target
        .map(|value| canonical_target(loc, value))
        .transpose()?;
    let hidden = match target {
        Some(_) => BTreeSet::new(),
        None => hidden_targets(loc),
    };
    let available = available_categories(loc)?;
    let store = read_store(loc)?;
    let mut links: Vec<serde_json::Value> = store["harnessTags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| link_view(loc, entry, &available))
        .filter(|entry| {
            !entry["target"]
                .as_str()
                .is_some_and(|target| hidden.contains(target))
        })
        .filter(|entry| {
            target
                .as_ref()
                .map(|target| entry["target"].as_str() == Some(target))
                .unwrap_or(true)
        })
        .collect();
    links.sort_by(|a, b| a["target"].as_str().cmp(&b["target"].as_str()));
    Ok(serde_json::json!({ "links": links }))
}

#[derive(Clone)]
struct TargetLink {
    target: String,
    categories: Vec<String>,
    linked_installs: Vec<String>,
    kept_installs: Vec<String>,
}

/// 请求里点名的目标；空表示全部。
fn target_filter(loc: &LegacyLocations, targets: &[String]) -> AppResult<BTreeSet<String>> {
    targets
        .iter()
        .map(|target| canonical_target(loc, target))
        .collect()
}

fn target_links(loc: &LegacyLocations, targets: &[String]) -> AppResult<Vec<TargetLink>> {
    let filter = target_filter(loc, targets)?;
    let hidden = hidden_targets(loc);
    let store = read_store(loc)?;
    let mut out = Vec::new();
    for entry in store["harnessTags"].as_array().into_iter().flatten() {
        let Some(target) = entry["harness"].as_str() else {
            continue;
        };
        if canonical_target(loc, target).ok().as_deref() != Some(target) {
            continue;
        }
        if !filter.is_empty() && !filter.contains(target) {
            continue;
        }
        if filter.is_empty() && hidden.contains(target) {
            continue;
        }
        let linked = TargetLink {
            target: target.to_string(),
            categories: sorted_unique(string_list(entry, "linkedCategories")),
            linked_installs: sorted_unique(string_list(entry, "linkedInstalls")),
            kept_installs: sorted_unique(string_list(entry, "keptInstalls")),
        };
        if !linked.categories.is_empty()
            || !linked.linked_installs.is_empty()
            || !linked.kept_installs.is_empty()
        {
            out.push(linked);
        }
    }
    out.sort_by(|a, b| a.target.cmp(&b.target));
    Ok(out)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinkPreviewFingerprint<'a> {
    format_version: u32,
    targets: &'a [String],
    links: &'a serde_json::Value,
    items: &'a [serde_json::Value],
    conflicts: &'a [serde_json::Value],
    per_skill_preview_ids: &'a BTreeMap<String, String>,
}

/// 手动保留且不匹配任何关联分类的项直接由安装记录构造，不经过 per-skill 分发预览。
fn kept_item_value(
    loc: &LegacyLocations,
    target: &str,
    record: crate::library_install::InstallRecord,
) -> serde_json::Value {
    let harness = local_harnesses(loc)
        .into_iter()
        .find(|harness| harness.agent_id == record.agent_id);
    let observed = if fs::symlink_metadata(&record.path).is_ok() {
        "present"
    } else {
        "absent"
    };
    serde_json::json!({
        "id": format!("{}@{target}", record.skill),
        "action": "keep",
        "cause": "已手动保留，不受关联变化影响",
        "target": target,
        "targetName": target_name(loc, target),
        "agentId": record.agent_id,
        "skillsPath": harness.map(|harness| harness.skills_path),
        "path": record.path,
        "status": "kept",
        "variant": record.variant,
        "selection": record.selection,
        "mode": record.mode,
        "version": record.version,
        "revision": record.revision,
        "observed": observed,
        "selectable": false,
        "defaultSelected": false,
        "skill": record.skill,
        "linkedBy": [],
        "kept": true,
    })
}

fn merge_groups(loc: &LegacyLocations, items: &[serde_json::Value]) -> Vec<serde_json::Value> {
    let targets: BTreeSet<&str> = items
        .iter()
        .filter_map(|item| item["target"].as_str())
        .collect();
    let mut groups = Vec::new();
    for target in targets {
        let ids: Vec<String> = items
            .iter()
            .filter(|item| item["target"].as_str() == Some(target))
            .filter_map(|item| item["id"].as_str().map(str::to_string))
            .collect();
        let first = items
            .iter()
            .find(|item| item["target"].as_str() == Some(target));
        let mut group = serde_json::json!({
            "target": target,
            "targetName": first
                .and_then(|item| item["targetName"].as_str())
                .map(str::to_string)
                .unwrap_or_else(|| target_name(loc, target)),
            "items": ids,
        });
        if let Some(agent_id) = first.and_then(|item| item["agentId"].as_str()) {
            group["agentId"] = serde_json::json!(agent_id);
        }
        if let Some(skills_path) = first.and_then(|item| item["skillsPath"].as_str()) {
            group["skillsPath"] = serde_json::json!(skills_path);
        }
        groups.push(group);
    }
    groups
}

/// 只读生成关联分发建议；不写 Harness、资源库、安装记录或关联记录。
pub fn preview_link_distribution(
    loc: &LegacyLocations,
    req: &LinkDistributionRequest,
) -> AppResult<serde_json::Value> {
    link_preview(loc, req, &Check::shown())
}

/// 供显示时可用缓存；关联分发执行前必须传 Check::Fresh。
fn link_preview(
    loc: &LegacyLocations,
    req: &LinkDistributionRequest,
    check: &Check,
) -> AppResult<serde_json::Value> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let links = target_links(loc, &req.targets)?;
    let filter = target_filter(loc, &req.targets)?;
    let links_listing = list_links(loc, None)?["links"].clone();
    let index = read_index(loc)?;
    let hidden = crate::store::read_hidden_agent_ids(&loc.data_dir);
    let mut installs = install_records(loc)?;
    installs.retain(|record| !hidden.contains(&record.agent_id));
    let harnesses = local_harnesses(loc);
    let mut items = Vec::new();
    let mut conflicts = Vec::new();
    let mut per_skill_preview_ids = BTreeMap::new();

    for skill in &index.skills {
        let mut targets = Vec::new();
        let mut removes = Vec::new();
        let mut kept_records = Vec::new();
        let mut linked_by: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for link in &links {
            let mut matched = Vec::new();
            for linked_category in &link.categories {
                let wanted = normalize(linked_category);
                if skill
                    .categories
                    .iter()
                    .any(|category| normalize(&category.name) == wanted)
                {
                    matched.push(linked_category.clone());
                }
            }
            if !matched.is_empty() {
                matched.sort();
                targets.push(link.target.clone());
                linked_by.insert(link.target.clone(), matched);
            } else {
                let install_record = installs.iter().find(|record| {
                    record.skill == skill.name
                        && crate::library_install::record_covers(&harnesses, record, &link.target)
                });
                let is_kept = link
                    .kept_installs
                    .iter()
                    .any(|name| normalize(name) == normalize(&skill.name));
                if is_kept {
                    if let Some(record) = install_record {
                        kept_records.push((link.target.clone(), record.clone()));
                    }
                    continue;
                }
                let was_link_installed = link
                    .linked_installs
                    .iter()
                    .any(|name| normalize(name) == normalize(&skill.name));
                if was_link_installed && install_record.is_some() {
                    removes.push(link.target.clone());
                }
            }
        }
        for (target, record) in kept_records {
            items.push(kept_item_value(loc, &target, record));
        }
        if targets.is_empty() && removes.is_empty() {
            continue;
        }
        let preview = crate::distribution::distribution_preview(
            loc,
            &crate::distribution::DistributionRequest {
                skill: skill.name.clone(),
                targets,
                removes,
                replaces: Vec::new(),
                choices: Vec::new(),
                preview_id: None,
                select: Vec::new(),
                deselect: Vec::new(),
            },
            check,
        )?;
        per_skill_preview_ids.insert(skill.name.clone(), preview.preview_id.clone());
        for item in preview
            .items
            .into_iter()
            .filter(|item| item.action != "register")
        {
            let target = item.install.target.clone();
            let target_name = item.install.target_name.clone();
            let action = item.action.clone();
            let mut value = serde_json::to_value(item)?;
            let object = value
                .as_object_mut()
                .ok_or_else(|| AppError::Message("分发项序列化格式无效".to_string()))?;
            object.insert("skill".to_string(), serde_json::json!(skill.name));
            object.insert(
                "linkedBy".to_string(),
                serde_json::json!(linked_by.get(&target).cloned().unwrap_or_default()),
            );
            object.insert("kept".to_string(), serde_json::json!(false));
            if action == "remove" {
                object.insert(
                    "cause".to_string(),
                    serde_json::json!(format!(
                        "卸载建议：{} 已不属于 {} 关联的任何分类",
                        skill.name, target_name
                    )),
                );
            }
            items.push(value);
        }
        for conflict in preview.conflicts {
            conflicts.push(serde_json::to_value(conflict)?);
        }
    }

    for display in crate::library_deletions::deleted_skill_names(loc, &index) {
        let normalized_name = normalize(&display);
        // 卸载建议不看有没有分类关联：手动安装的也要在这里出现。
        let removes: Vec<String> = installs
            .iter()
            .filter(|record| normalize(&record.skill) == normalized_name)
            .map(|record| record.target.clone())
            .filter(|target| filter.is_empty() || filter.contains(target))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if removes.is_empty() {
            continue;
        }
        let preview = crate::distribution::distribution_preview(
            loc,
            &crate::distribution::DistributionRequest {
                skill: display.clone(),
                targets: Vec::new(),
                removes,
                replaces: Vec::new(),
                choices: Vec::new(),
                preview_id: None,
                select: Vec::new(),
                deselect: Vec::new(),
            },
            check,
        )?;
        per_skill_preview_ids.insert(display.clone(), preview.preview_id.clone());
        for item in preview
            .items
            .into_iter()
            .filter(|item| item.action != "register")
        {
            let mut value = serde_json::to_value(item)?;
            let object = value
                .as_object_mut()
                .ok_or_else(|| AppError::Message("分发项序列化格式无效".to_string()))?;
            object.insert("skill".to_string(), serde_json::json!(display));
            object.insert("linkedBy".to_string(), serde_json::json!([]));
            object.insert("kept".to_string(), serde_json::json!(false));
            items.push(value);
        }
        for conflict in preview.conflicts {
            conflicts.push(serde_json::to_value(conflict)?);
        }
    }

    let normalized_targets: Vec<String> = links.iter().map(|link| link.target.clone()).collect();
    let groups = merge_groups(loc, &items);
    let fingerprint = crate::hash::stable_fingerprint(&LinkPreviewFingerprint {
        format_version: 1,
        targets: &normalized_targets,
        links: &links_listing,
        items: &items,
        conflicts: &conflicts,
        per_skill_preview_ids: &per_skill_preview_ids,
    })?;
    Ok(serde_json::json!({
        "executed": false,
        "previewId": format!("lp-{}", &fingerprint[..32]),
        "links": links_listing,
        "groups": groups,
        "items": items,
        "conflicts": conflicts,
    }))
}

pub(crate) fn validate_confirmation(
    preview: &serde_json::Value,
    req: &LinkDistributionRequest,
) -> AppResult<BTreeSet<String>> {
    let expected = req
        .preview_id
        .as_ref()
        .ok_or_else(|| AppError::Message("缺少 --preview-id".to_string()))?;
    let actual = preview["previewId"].as_str().unwrap_or_default();
    if expected != actual {
        return Err(AppError::Message(format!(
            "预览生成后目标目录或资源库发生了变化，预览编号已失效，需要重新确认；新的预览编号：{actual}"
        )));
    }
    let items = preview["items"]
        .as_array()
        .ok_or_else(|| AppError::Message("关联分发预览缺少 items".to_string()))?;
    let mut ids = BTreeSet::new();
    for item in items {
        if let Some(id) = item["id"].as_str() {
            ids.insert(id.to_string());
        }
    }
    for id in req.select.iter().chain(req.deselect.iter()) {
        if !ids.contains(id) {
            return Err(AppError::Message(format!("分发项不存在：{id}")));
        }
    }
    for id in &req.select {
        let item = items
            .iter()
            .find(|item| item["id"].as_str() == Some(id))
            .expect("已校验存在");
        if item["selectable"].as_bool() != Some(true) {
            return Err(AppError::Message(format!("分发项不可执行，不能选择：{id}")));
        }
    }
    for id in &req.deselect {
        let item = items
            .iter()
            .find(|item| item["id"].as_str() == Some(id))
            .expect("已校验存在");
        if item["selectable"].as_bool() != Some(true) {
            return Err(AppError::Message(format!(
                "分发项不可执行，不能取消选择：{id}"
            )));
        }
    }
    let selected: BTreeSet<String> = items
        .iter()
        .filter(|item| item["defaultSelected"].as_bool() == Some(true))
        .filter_map(|item| item["id"].as_str().map(str::to_string))
        .chain(req.select.iter().cloned())
        .collect::<BTreeSet<_>>()
        .difference(&req.deselect.iter().cloned().collect())
        .cloned()
        .collect();
    for conflict in preview["conflicts"].as_array().into_iter().flatten() {
        let conflict_items: Vec<&str> = conflict["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str())
            .collect();
        let chosen: Vec<&&str> = conflict_items
            .iter()
            .filter(|id| selected.contains(**id))
            .collect();
        if chosen.len() != 1 {
            let path = conflict["path"].as_str().unwrap_or_default();
            return Err(AppError::Message(format!(
                "目录 {} 有多个来源，必须选择其一才能继续：{}",
                path,
                conflict_items
                    .iter()
                    .map(|id| format!("--select {id}"))
                    .collect::<Vec<_>>()
                    .join(" 或 ")
            )));
        }
    }
    Ok(selected)
}

fn record_source_changes(loc: &LegacyLocations, items: &[serde_json::Value]) -> AppResult<()> {
    let mut store = read_store(loc)?;
    let mut changed = false;
    for item in items {
        if item["result"].as_str() != Some("succeeded") {
            continue;
        }
        let Some(skill) = item["skill"].as_str() else {
            continue;
        };
        let Some(target) = item["target"].as_str() else {
            continue;
        };
        let action = item["action"].as_str().unwrap_or_default();
        if !matches!(action, "install" | "remove") {
            continue;
        }
        let entry = ensure_entry(&mut store, target);
        let mut linked = string_list(entry, "linkedInstalls");
        let kept = string_list(entry, "keptInstalls");
        if action == "install" {
            if !linked
                .iter()
                .any(|name| normalize(name) == normalize(skill))
            {
                linked.push(skill.to_string());
                linked = sorted_unique(linked);
                set_string_list(entry, "linkedInstalls", linked);
                changed = true;
            }
        } else {
            let wanted = normalize(skill);
            let next_linked: Vec<String> = linked
                .into_iter()
                .filter(|name| normalize(name) != wanted)
                .collect();
            let next_kept: Vec<String> = kept
                .into_iter()
                .filter(|name| normalize(name) != wanted)
                .collect();
            if next_linked != string_list(entry, "linkedInstalls")
                || next_kept != string_list(entry, "keptInstalls")
            {
                set_string_list(entry, "linkedInstalls", sorted_unique(next_linked));
                set_string_list(entry, "keptInstalls", sorted_unique(next_kept));
                changed = true;
            }
        }
    }
    if changed {
        write_store(loc, &store)?;
    }
    Ok(())
}

/// 重算整体预览并核对编号，逐 Skill 复用 #17 确认执行，最后统一写来源记录。
pub fn confirm_link_distribution(
    loc: &LegacyLocations,
    req: &LinkDistributionRequest,
) -> AppResult<serde_json::Value> {
    let preview_request = LinkDistributionRequest {
        targets: req.targets.clone(),
        preview_id: None,
        select: Vec::new(),
        deselect: Vec::new(),
    };
    let mut overall = link_preview(loc, &preview_request, &Check::Fresh)?;
    let selected = validate_confirmation(&overall, req)?;
    let original_items = overall["items"].as_array().cloned().unwrap_or_default();
    let mut skills = Vec::new();
    for item in &original_items {
        if let Some(skill) = item["skill"].as_str() {
            if !skills.iter().any(|existing: &String| existing == skill) {
                skills.push(skill.to_string());
            }
        }
    }

    let mut confirmed_by_id: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    let mark_skill_failed = |confirmed_by_id: &mut BTreeMap<String, serde_json::Value>,
                             original_items: &[serde_json::Value],
                             skill: &str,
                             error: &str| {
        for item in original_items
            .iter()
            .filter(|item| item["skill"].as_str() == Some(skill))
        {
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            let mut failed = item.clone();
            failed["result"] = serde_json::json!("failed");
            failed["reason"] = serde_json::json!(error);
            confirmed_by_id.insert(id.to_string(), failed);
        }
    };
    for skill in skills {
        if let Err(error) = crate::library::fail_point(&format!("link-distribute:confirm:{skill}"))
        {
            mark_skill_failed(
                &mut confirmed_by_id,
                &original_items,
                &skill,
                &error.to_string(),
            );
            continue;
        }
        let mut targets = BTreeSet::new();
        let mut removes = BTreeSet::new();
        for item in original_items
            .iter()
            .filter(|item| item["skill"].as_str() == Some(skill.as_str()))
        {
            let Some(target) = item["target"].as_str() else {
                continue;
            };
            match item["action"].as_str() {
                Some("remove") => {
                    removes.insert(target.to_string());
                }
                Some("keep") => {}
                _ => {
                    targets.insert(target.to_string());
                }
            }
        }
        if targets.is_empty() && removes.is_empty() {
            continue;
        }
        let targets: Vec<String> = targets.into_iter().collect();
        let removes: Vec<String> = removes.into_iter().collect();
        let per_preview = match crate::distribution::preview_distribution(
            loc,
            &crate::distribution::DistributionRequest {
                skill: skill.clone(),
                targets: targets.clone(),
                removes: removes.clone(),
                replaces: Vec::new(),
                choices: Vec::new(),
                preview_id: None,
                select: Vec::new(),
                deselect: Vec::new(),
            },
        ) {
            Ok(preview) => preview,
            Err(error) => {
                mark_skill_failed(
                    &mut confirmed_by_id,
                    &original_items,
                    &skill,
                    &error.to_string(),
                );
                continue;
            }
        };
        let mut select = Vec::new();
        let mut deselect = Vec::new();
        for item in &per_preview.items {
            if item.action == "register" {
                continue;
            }
            let is_selected = selected.contains(&item.id);
            if is_selected && !item.default_selected {
                select.push(item.id.clone());
            }
            if !is_selected && item.default_selected {
                deselect.push(item.id.clone());
            }
        }
        let confirmed = match crate::distribution::confirm_distribution(
            loc,
            &crate::distribution::DistributionRequest {
                skill: skill.clone(),
                targets,
                removes,
                replaces: Vec::new(),
                choices: Vec::new(),
                preview_id: Some(per_preview.preview_id),
                select,
                deselect,
            },
        ) {
            Ok(confirmed) => confirmed,
            Err(error) => {
                mark_skill_failed(
                    &mut confirmed_by_id,
                    &original_items,
                    &skill,
                    &error.to_string(),
                );
                continue;
            }
        };
        for item in confirmed
            .items
            .into_iter()
            .filter(|item| item.action != "register")
        {
            let id = item.id.clone();
            let mut value = serde_json::to_value(item)?;
            if let Some(original) = original_items
                .iter()
                .find(|original| original["id"].as_str() == Some(id.as_str()))
            {
                for key in ["skill", "linkedBy", "kept"] {
                    value[key] = original[key].clone();
                }
            }
            confirmed_by_id.insert(id, value);
        }
    }

    let mut merged = Vec::new();
    for original in original_items {
        let id = original["id"].as_str().unwrap_or_default();
        if let Some(confirmed) = confirmed_by_id.get(id) {
            merged.push(confirmed.clone());
        } else {
            let mut skipped = original.clone();
            skipped["result"] = serde_json::json!("skipped");
            skipped["reason"] = if original["action"].as_str() == Some("keep") {
                serde_json::json!("已手动保留，无需执行")
            } else {
                serde_json::json!("未执行，请重新预览")
            };
            merged.push(skipped);
        }
    }
    let succeeded = merged
        .iter()
        .filter(|item| item["result"].as_str() == Some("succeeded"))
        .count();
    let skipped = merged
        .iter()
        .filter(|item| item["result"].as_str() == Some("skipped"))
        .count();
    let failed = merged
        .iter()
        .filter(|item| item["result"].as_str() == Some("failed"))
        .count();
    record_source_changes(loc, &merged)?;
    overall["executed"] = serde_json::json!(true);
    overall["items"] = serde_json::json!(merged);
    overall["summary"] = serde_json::json!({
        "succeeded": succeeded,
        "skipped": skipped,
        "failed": failed,
    });
    overall["links"] = list_links(loc, None)?["links"].clone();
    Ok(overall)
}

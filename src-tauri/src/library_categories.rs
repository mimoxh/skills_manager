//! 工单 #20：技能分类体系与手动锁定。写操作先物化有效分类清单再原子写索引。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{check_isolation_containment, library_initialized, LegacyLocations},
    library::{LibraryCategory, LibraryIndex},
    library_revisions::{list_library, read_index, write_index_atomic, LibraryListing},
};
use serde::Serialize;
use std::{collections::BTreeMap, fs, path::PathBuf};

pub const PRESET_CATEGORIES: [&str; 5] = ["开发", "文档", "数据", "设计", "效率"];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryListing {
    pub categories: Vec<CategoryCount>,
    pub uncategorized_count: usize,
    pub skill_count: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryCount {
    pub name: String,
    pub skill_count: usize,
    pub locked_skill_count: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryDeleteImpact {
    pub skills: Vec<CategoryDeleteImpactSkill>,
    pub becomes_uncategorized: Vec<String>,
    pub linked_harnesses: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryDeleteImpactSkill {
    pub name: String,
    pub locked: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestionOutcome {
    pub applied: Vec<String>,
    pub skipped_locked: Vec<String>,
    pub rejected: Vec<SuggestionRejection>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestionRejection {
    pub skill: String,
    pub reason: String,
}

pub struct CategorySuggestion {
    pub skill: String,
    pub categories: Vec<String>,
}

pub enum CategoryFilter {
    All,
    Category(String),
    Uncategorized,
}

fn uninitialized_error() -> AppError {
    AppError::Message(
        "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
    )
}

fn library_path(loc: &LegacyLocations) -> PathBuf {
    loc.data_dir.join("library")
}

fn validate_category_name(name: &str) -> AppResult<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::Message("分类名不能为空".to_string()));
    }
    if trimmed.chars().count() > 64 {
        return Err(AppError::Message(format!(
            "分类名「{trimmed}」超过 64 个字符"
        )));
    }
    if trimmed.chars().any(|ch| ch.is_control()) {
        return Err(AppError::Message(format!(
            "分类名「{trimmed}」包含控制字符"
        )));
    }
    Ok(trimmed.to_string())
}

fn normalize(name: &str) -> String {
    crate::util::normalize_title(name)
}

/// 有效分类清单 = 顶层 categories ∪ 所有 Skill 条目里的分类名 ∪（未 applied 时）预设清单；
/// 去重按 normalize_title（保留先出现的写法），按字符串排序。
pub(crate) fn effective_categories(index: &LibraryIndex) -> Vec<String> {
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    let mut insert = |name: &str| {
        seen.entry(normalize(name))
            .or_insert_with(|| name.to_string());
    };
    for name in &index.categories {
        insert(name);
    }
    for skill in &index.skills {
        for category in &skill.categories {
            insert(&category.name);
        }
    }
    if !index.category_presets_applied {
        for preset in PRESET_CATEGORIES {
            insert(preset);
        }
    }
    let mut list: Vec<String> = seen.into_values().collect();
    list.sort();
    list
}

/// 本模块任何一次实际写入都把有效清单物化进顶层 categories 并置 categoryPresetsApplied=true。
fn materialize(index: &mut LibraryIndex) {
    index.categories = effective_categories(index);
    index.category_presets_applied = true;
}

/// Skill 锁定 ⇔ 其任一分类条目 locked=true。
pub(crate) fn categories_locked(categories: &[LibraryCategory]) -> bool {
    categories.iter().any(|category| category.locked)
}

fn prepare_write(loc: &LegacyLocations) -> AppResult<LibraryIndex> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    read_index(loc)
}

fn available_categories_hint(index: &LibraryIndex) -> String {
    let available = effective_categories(index);
    format!(
        "可用分类：{}；如需新分类请先运行 library-category-add <名称>",
        if available.is_empty() {
            "（无）".to_string()
        } else {
            available.join("、")
        }
    )
}

/// 只读列出分类计数；清单为有效分类（含未物化时的预设）。
pub fn list_categories(loc: &LegacyLocations) -> AppResult<CategoryListing> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let index = read_index(loc)?;
    let effective = effective_categories(&index);
    let mut categories = Vec::new();
    for name in &effective {
        let wanted = normalize(name);
        let mut skill_count = 0;
        let mut locked_skill_count = 0;
        for skill in &index.skills {
            if let Some(entry) = skill
                .categories
                .iter()
                .find(|category| normalize(&category.name) == wanted)
            {
                skill_count += 1;
                if entry.locked {
                    locked_skill_count += 1;
                }
            }
        }
        categories.push(CategoryCount {
            name: name.clone(),
            skill_count,
            locked_skill_count,
        });
    }
    let uncategorized_count = index
        .skills
        .iter()
        .filter(|skill| skill.categories.is_empty())
        .count();
    Ok(CategoryListing {
        categories,
        uncategorized_count,
        skill_count: index.skills.len(),
    })
}

pub fn add_category(loc: &LegacyLocations, name: &str) -> AppResult<serde_json::Value> {
    let name = validate_category_name(name)?;
    let mut index = prepare_write(loc)?;
    if effective_categories(&index)
        .iter()
        .any(|existing| normalize(existing) == normalize(&name))
    {
        return Err(AppError::Message(format!(
            "分类「{name}」已存在，未做任何改动"
        )));
    }
    materialize(&mut index);
    index.categories.push(name.clone());
    index.categories.sort();
    write_index_atomic(&library_path(loc), &index)?;
    Ok(serde_json::json!({
        "status": "added",
        "category": name,
    }))
}

pub fn rename_category(
    loc: &LegacyLocations,
    from: &str,
    to: &str,
) -> AppResult<serde_json::Value> {
    let from = validate_category_name(from)?;
    let to = validate_category_name(to)?;
    let mut index = prepare_write(loc)?;
    let effective = effective_categories(&index);
    let wanted = normalize(&from);
    let Some(stored) = effective.iter().find(|name| normalize(name) == wanted) else {
        return Err(AppError::Message(format!(
            "没有名为「{from}」的分类；{}",
            available_categories_hint(&index)
        )));
    };
    let stored = stored.clone();
    if to != stored {
        let target = normalize(&to);
        if let Some(other) = effective
            .iter()
            .find(|name| normalize(name) == target && normalize(name) != wanted)
        {
            return Err(AppError::Message(format!(
                "目标分类与已有分类「{other}」重名，未做任何改动"
            )));
        }
    }
    if to == stored {
        return Ok(serde_json::json!({
            "status": "unchanged",
            "from": stored,
            "to": to,
            "skills": Vec::<String>::new(),
        }));
    }
    materialize(&mut index);
    for name in &mut index.categories {
        if normalize(name) == wanted {
            *name = to.clone();
        }
    }
    let mut affected = Vec::new();
    for skill in &mut index.skills {
        let mut touched = false;
        for category in &mut skill.categories {
            if normalize(&category.name) == wanted {
                category.name = to.clone();
                touched = true;
            }
        }
        if touched {
            affected.push(skill.name.clone());
        }
    }
    affected.sort();
    index.categories.sort();
    for final_name in index.category_renames.values_mut() {
        if normalize(final_name) == wanted {
            *final_name = to.clone();
        }
    }
    index
        .category_renames
        .insert(normalize(&stored), to.clone());
    write_index_atomic(&library_path(loc), &index)?;
    crate::harness_category_links::rename_linked_category(loc, &stored, &to)?;
    Ok(serde_json::json!({
        "status": "renamed",
        "from": stored,
        "to": to,
        "skills": affected,
    }))
}

fn find_skill_entries<'a>(index: &'a LibraryIndex, wanted: &str) -> Vec<(&'a str, bool, usize)> {
    let mut out = Vec::new();
    for skill in &index.skills {
        for category in &skill.categories {
            if normalize(&category.name) == wanted {
                out.push((skill.name.as_str(), category.locked, skill.categories.len()));
            }
        }
    }
    out
}

/// 删除影响：使用该分类的 Skill（含锁定）、删除后变为待分类的 Skill、关联的 Harness。
pub fn category_delete_impact(
    loc: &LegacyLocations,
    name: &str,
) -> AppResult<CategoryDeleteImpact> {
    if !library_initialized(loc) {
        return Err(uninitialized_error());
    }
    let index = read_index(loc)?;
    let wanted = normalize(name.trim());
    let mut skills = Vec::new();
    let mut becomes_uncategorized = Vec::new();
    for (skill, locked, count) in find_skill_entries(&index, &wanted) {
        skills.push(CategoryDeleteImpactSkill {
            name: skill.to_string(),
            locked,
        });
        if count == 1 {
            becomes_uncategorized.push(skill.to_string());
        }
    }
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    becomes_uncategorized.sort();
    Ok(CategoryDeleteImpact {
        skills,
        becomes_uncategorized,
        linked_harnesses: linked_harnesses(loc, name),
    })
}

/// 读取 data/harness-tags.json 中关联了该分类的 Harness 名称；文件缺失或不可解析时为空。
/// 注意：这里只提供删除提示用的只读关联查询；持久的 Harness↔分类关联语义属于工单 #22。
pub(crate) fn linked_harnesses(loc: &LegacyLocations, name: &str) -> Vec<String> {
    let wanted = normalize(name.trim());
    let Ok(text) = fs::read_to_string(loc.data_dir.join("harness-tags.json")) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let mut harnesses = Vec::new();
    if let Some(entries) = value["harnessTags"].as_array() {
        for entry in entries {
            let linked = entry["linkedCategories"].as_array();
            let matches = linked
                .map(|list| {
                    list.iter()
                        .filter_map(|item| item.as_str())
                        .any(|item| normalize(item) == wanted)
                })
                .unwrap_or(false);
            if matches {
                if let Some(harness) = entry["harness"].as_str() {
                    harnesses.push(harness.to_string());
                }
            }
        }
    }
    harnesses.sort();
    harnesses.dedup();
    harnesses
}

pub fn delete_category(
    loc: &LegacyLocations,
    name: &str,
    confirmed: bool,
) -> AppResult<serde_json::Value> {
    let name = validate_category_name(name)?;
    let mut index = prepare_write(loc)?;
    let effective = effective_categories(&index);
    let wanted = normalize(&name);
    let Some(stored) = effective.iter().find(|item| normalize(item) == wanted) else {
        return Err(AppError::Message(format!(
            "没有名为「{name}」的分类；{}",
            available_categories_hint(&index)
        )));
    };
    let stored = stored.clone();
    let impact = category_delete_impact(loc, &stored)?;
    if !confirmed && (!impact.skills.is_empty() || !impact.linked_harnesses.is_empty()) {
        return Ok(serde_json::json!({
            "status": "confirmationRequired",
            "category": stored,
            "impact": impact,
        }));
    }
    materialize(&mut index);
    index.categories.retain(|item| normalize(item) != wanted);
    for skill in &mut index.skills {
        skill
            .categories
            .retain(|entry| normalize(&entry.name) != wanted);
    }
    write_index_atomic(&library_path(loc), &index)?;
    Ok(serde_json::json!({
        "status": "deleted",
        "category": stored,
        "impact": impact,
    }))
}

fn find_skill_mut<'a>(
    index: &'a mut LibraryIndex,
    skill: &str,
) -> AppResult<&'a mut crate::library::LibrarySkill> {
    let wanted = normalize(skill);
    index
        .skills
        .iter_mut()
        .find(|item| normalize(&item.name) == wanted)
        .ok_or_else(|| AppError::Message(format!("资源库中没有名为「{skill}」的 Skill")))
}

fn resolve_categories(index: &LibraryIndex, categories: &[String]) -> AppResult<Vec<String>> {
    let effective = effective_categories(index);
    let mut resolved: Vec<String> = Vec::new();
    for name in categories {
        let name = validate_category_name(name)?;
        let wanted = normalize(&name);
        let Some(stored) = effective.iter().find(|item| normalize(item) == wanted) else {
            return Err(AppError::Message(format!(
                "没有名为「{name}」的分类；{}",
                available_categories_hint(index)
            )));
        };
        if !resolved.iter().any(|item| normalize(item) == wanted) {
            resolved.push(stored.clone());
        }
    }
    resolved.sort();
    Ok(resolved)
}

pub fn set_skill_categories(
    loc: &LegacyLocations,
    skill: &str,
    categories: &[String],
) -> AppResult<serde_json::Value> {
    let mut index = prepare_write(loc)?;
    let resolved = resolve_categories(&index, categories)?;
    let wanted_lock = !resolved.is_empty();
    let skill_name;
    let unchanged;
    {
        let entry = find_skill_mut(&mut index, skill)?;
        skill_name = entry.name.clone();
        let current: Vec<String> = entry
            .categories
            .iter()
            .map(|category| category.name.clone())
            .collect();
        unchanged = current == resolved
            && entry
                .categories
                .iter()
                .all(|category| category.locked == wanted_lock);
        if !unchanged {
            entry.categories = resolved
                .iter()
                .map(|name| LibraryCategory {
                    name: name.clone(),
                    locked: wanted_lock,
                })
                .collect();
        }
    }
    if unchanged {
        return Ok(serde_json::json!({
            "status": "unchanged",
            "skill": skill_name,
            "categories": resolved,
            "locked": wanted_lock,
        }));
    }
    materialize(&mut index);
    write_index_atomic(&library_path(loc), &index)?;
    Ok(serde_json::json!({
        "status": "updated",
        "skill": skill_name,
        "categories": resolved,
        "locked": wanted_lock,
    }))
}

pub fn unlock_skill_categories(loc: &LegacyLocations, skill: &str) -> AppResult<serde_json::Value> {
    let mut index = prepare_write(loc)?;
    let skill_name;
    let categories: Vec<String>;
    let changed;
    {
        let entry = find_skill_mut(&mut index, skill)?;
        skill_name = entry.name.clone();
        categories = entry
            .categories
            .iter()
            .map(|category| category.name.clone())
            .collect();
        changed = entry.categories.iter().any(|category| category.locked);
        if changed {
            for category in &mut entry.categories {
                category.locked = false;
            }
        }
    }
    if !changed {
        return Ok(serde_json::json!({
            "status": "unchanged",
            "skill": skill_name,
            "categories": categories,
            "locked": false,
        }));
    }
    materialize(&mut index);
    write_index_atomic(&library_path(loc), &index)?;
    Ok(serde_json::json!({
        "status": "unlocked",
        "skill": skill_name,
        "categories": categories,
        "locked": false,
    }))
}

/// 工单 #21 自动分类的写入口：锁定的 Skill 跳过，未知 Skill/分类拒绝，其余以 locked:false 覆盖。
/// 调用方刚联网回来、不占维护锁，所以在这里取锁，不与同步写回互相覆盖。
pub fn apply_category_suggestions(
    loc: &LegacyLocations,
    suggestions: &[CategorySuggestion],
) -> AppResult<SuggestionOutcome> {
    crate::change_gate::exclusive(loc, || apply_suggestions(loc, suggestions))
}

fn apply_suggestions(
    loc: &LegacyLocations,
    suggestions: &[CategorySuggestion],
) -> AppResult<SuggestionOutcome> {
    let mut index = prepare_write(loc)?;
    let mut outcome = SuggestionOutcome {
        applied: Vec::new(),
        skipped_locked: Vec::new(),
        rejected: Vec::new(),
    };
    let mut any_change = false;
    for suggestion in suggestions {
        let wanted = normalize(&suggestion.skill);
        let Some(position) = index
            .skills
            .iter()
            .position(|skill| normalize(&skill.name) == wanted)
        else {
            outcome.rejected.push(SuggestionRejection {
                skill: suggestion.skill.clone(),
                reason: format!("资源库中没有名为「{}」的 Skill", suggestion.skill),
            });
            continue;
        };
        if suggestion.categories.is_empty() {
            outcome.rejected.push(SuggestionRejection {
                skill: index.skills[position].name.clone(),
                reason: "建议的分类为空，拒绝清空分类".to_string(),
            });
            continue;
        }
        if categories_locked(&index.skills[position].categories) {
            outcome
                .skipped_locked
                .push(index.skills[position].name.clone());
            continue;
        }
        let resolved = match resolve_categories(&index, &suggestion.categories) {
            Ok(resolved) => resolved,
            Err(error) => {
                outcome.rejected.push(SuggestionRejection {
                    skill: index.skills[position].name.clone(),
                    reason: error.to_string(),
                });
                continue;
            }
        };
        let skill = &mut index.skills[position];
        let next: Vec<LibraryCategory> = resolved
            .iter()
            .map(|name| LibraryCategory {
                name: name.clone(),
                locked: false,
            })
            .collect();
        if skill.categories != next {
            skill.categories = next;
            any_change = true;
        }
        outcome.applied.push(skill.name.clone());
    }
    if any_change {
        materialize(&mut index);
        write_index_atomic(&library_path(loc), &index)?;
    }
    Ok(outcome)
}

/// 只读筛选资源库列表；未知分类报错并列出可用分类。
pub fn list_library_filtered(
    loc: &LegacyLocations,
    filter: &CategoryFilter,
) -> AppResult<LibraryListing> {
    let mut listing = list_library(loc)?;
    match filter {
        CategoryFilter::All => {}
        CategoryFilter::Uncategorized => {
            listing.skills.retain(|skill| skill.categories.is_empty());
        }
        CategoryFilter::Category(name) => {
            let index = read_index(loc)?;
            let wanted = normalize(name.trim());
            let effective = effective_categories(&index);
            if !effective.iter().any(|item| normalize(item) == wanted) {
                return Err(AppError::Message(format!(
                    "没有名为「{}」的分类；{}",
                    name.trim(),
                    available_categories_hint(&index)
                )));
            }
            listing.skills.retain(|skill| {
                skill
                    .categories
                    .iter()
                    .any(|category| normalize(&category.name) == wanted)
            });
        }
    }
    Ok(listing)
}

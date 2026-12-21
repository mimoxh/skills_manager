//! 同名冲突的决定与执行（#29，DESIGN §4）：决定条目、拥有方重构、拉取重新映射与确认前忽略。

use crate::{
    error::{AppError, AppResult},
    library::LibraryIndex,
    library_sync_meta::{encode_key_part, normalized_clock, MetaItem},
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// 冲突/决定 id：samename/<编码后的规范化名>/<排序远端修订按 \n 连接的 sha256 前 12 位>。
pub(crate) fn conflict_id(normalized: &str, revisions: &BTreeSet<String>) -> String {
    let joined = revisions.iter().cloned().collect::<Vec<_>>().join("\n");
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    hasher.update(joined.as_bytes());
    let hex: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("samename/{}/{}", encode_key_part(normalized), &hex[..12])
}

/// 按需计算一条同名冲突记录的 id（不落进 state/status 序列化）。
pub(crate) fn same_name_id_of(conflict: &crate::library_sync::SameNameConflict) -> String {
    let normalized = crate::util::normalize_title(&conflict.skill);
    let revisions: BTreeSet<String> = conflict
        .revisions
        .iter()
        .map(|revision| revision.revision.clone())
        .collect();
    conflict_id(&normalized, &revisions)
}

#[derive(Clone, Debug)]
pub(crate) struct Decision {
    pub(crate) key: String,
    pub(crate) normalized: String,
    pub(crate) revisions: BTreeSet<String>,
    pub(crate) choice: String,
    pub(crate) name: String,
}

fn parse_decision_value(key: &str, value: &Value) -> Option<Decision> {
    let skill = value.get("skill")?.as_str()?.to_string();
    let revisions: BTreeSet<String> = value
        .get("revisions")?
        .as_array()?
        .iter()
        .filter_map(|revision| revision.as_str().map(str::to_string))
        .collect();
    let choice = value.get("choice")?.as_str()?.to_string();
    let name = value.get("name")?.as_str()?.to_string();
    Some(Decision {
        key: key.to_string(),
        normalized: crate::util::normalize_title(&skill),
        revisions,
        choice,
        name,
    })
}

/// meta_base 里全部生效（非 null）的同名决定。
pub(crate) fn decisions_in_base(meta_base: &BTreeMap<String, MetaItem>) -> Vec<Decision> {
    meta_base
        .iter()
        .filter(|(key, item)| {
            crate::library_sync_meta::metadata_kind(key) == Some("sameNameDecision")
                && !item.value.is_null()
        })
        .filter_map(|(key, item)| parse_decision_value(key, &item.value))
        .collect()
}

fn rekey_meta(meta_base: &mut BTreeMap<String, MetaItem>, renames: &[(String, String)]) {
    for (from, to) in renames {
        if from == to {
            continue;
        }
        if meta_base.contains_key(to) {
            // 目标键已存在：保留目标，丢弃来源。
            meta_base.remove(from);
        } else if let Some(item) = meta_base.remove(from) {
            meta_base.insert(to.clone(), item);
        }
    }
}

fn merge_variant_into(skill: &mut crate::library::LibrarySkill, from_position: usize, name: &str) {
    let source = skill.variants.remove(from_position);
    if let Some(target) = skill
        .variants
        .iter_mut()
        .find(|variant| variant.name == name)
    {
        for version in source.versions {
            if let Some(existing) = target
                .versions
                .iter_mut()
                .find(|existing| existing.version == version.version)
            {
                for revision in version.revisions {
                    if !existing
                        .revisions
                        .iter()
                        .any(|kept| kept.revision == revision.revision)
                    {
                        existing.revisions.push(revision);
                    }
                }
            } else {
                target.versions.push(version);
            }
        }
    } else {
        let mut renamed = source;
        renamed.name = name.to_string();
        skill.variants.push(renamed);
    }
}

/// 拥有方应用远端决定（DESIGN §4）：返回 Ok(索引是否变化)；Err 由调用方按暂缓处理。
pub(crate) fn apply_decision(
    index: &mut LibraryIndex,
    meta_base: &mut BTreeMap<String, MetaItem>,
    value: &Value,
) -> Result<bool, String> {
    let Some(decision) = parse_decision_value("", value) else {
        return Err("malformed".to_string());
    };
    let Some(skill_position) = index.skills.iter().position(|skill| {
        crate::util::normalize_title(&skill.name) == decision.normalized
            && skill.variants.iter().any(|variant| {
                variant.versions.iter().any(|version| {
                    version
                        .revisions
                        .iter()
                        .any(|revision| decision.revisions.contains(&revision.revision))
                })
            })
    }) else {
        // 本机不含决定里的修订：无操作。
        return Ok(false);
    };

    match decision.choice.as_str() {
        "history" | "variant" => {
            // 找到含决定修订的变体；name 不同则整体改名或并入。
            let skill = &mut index.skills[skill_position];
            let Some(variant_position) = skill.variants.iter().position(|variant| {
                variant.versions.iter().any(|version| {
                    version
                        .revisions
                        .iter()
                        .any(|revision| decision.revisions.contains(&revision.revision))
                })
            }) else {
                return Ok(false);
            };
            let old_variant = skill.variants[variant_position].name.clone();
            if old_variant != decision.name {
                merge_variant_into(skill, variant_position, &decision.name);
            }
            let skill_name = skill.name.clone();
            let mut renames = Vec::new();
            if old_variant != decision.name {
                for suffix in ["targets", "recommended"] {
                    renames.push((
                        format!(
                            "variant/{}/{}/{}",
                            encode_key_part(&crate::util::normalize_title(&skill_name)),
                            encode_key_part(&old_variant),
                            suffix
                        ),
                        format!(
                            "variant/{}/{}/{}",
                            encode_key_part(&crate::util::normalize_title(&skill_name)),
                            encode_key_part(&decision.name),
                            suffix
                        ),
                    ));
                }
            }
            rekey_meta(meta_base, &renames);
            Ok(true)
        }
        "separate" => {
            let target_normalized = crate::util::normalize_title(&decision.name);
            let occupied = index.skills.iter().enumerate().any(|(position, skill)| {
                position != skill_position
                    && crate::util::normalize_title(&skill.name) == target_normalized
            });
            if occupied {
                return Err("nameTaken".to_string());
            }
            let old_name = index.skills[skill_position].name.clone();
            let old_normalized = crate::util::normalize_title(&old_name);
            if old_normalized == target_normalized {
                return Ok(false);
            }
            index.skills[skill_position].name = decision.name.clone();
            let mut renames = vec![(
                format!("skill/{}/categories", encode_key_part(&old_normalized)),
                format!("skill/{}/categories", encode_key_part(&target_normalized)),
            )];
            let variant_keys: Vec<String> = meta_base
                .keys()
                .filter(|key| {
                    key.starts_with(&format!("variant/{}/", encode_key_part(&old_normalized)))
                })
                .cloned()
                .collect();
            for key in variant_keys {
                renames.push((
                    key.clone(),
                    key.replacen(
                        &format!("variant/{}/", encode_key_part(&old_normalized)),
                        &format!("variant/{}/", encode_key_part(&target_normalized)),
                        1,
                    ),
                ));
            }
            rekey_meta(meta_base, &renames);
            Ok(true)
        }
        _ => Err("malformed".to_string()),
    }
}

/// 确认前忽略用的暂存：设备 D 的某 Skill 条目与决定 revisions 有交集。
#[derive(Default)]
pub(crate) struct DecisionScratch {
    // (normalized, device) -> decisions intersected
    intersects: BTreeMap<(String, String), BTreeSet<String>>,
}

impl DecisionScratch {
    pub(crate) fn note_intersect(&mut self, normalized: &str, device: &str, decision_key: &str) {
        self.intersects
            .entry((normalized.to_string(), device.to_string()))
            .or_default()
            .insert(decision_key.to_string());
    }

    pub(crate) fn intersecting_decisions(
        &self,
        normalized: &str,
        device: &str,
    ) -> Option<&BTreeSet<String>> {
        self.intersects
            .get(&(normalized.to_string(), device.to_string()))
    }
}

/// 校验 --decide 的选择与名称（全部零写入拒绝）；返回（choice, name）。
pub(crate) fn validate_decision(
    index: &LibraryIndex,
    conflict: &crate::library_sync::SameNameConflict,
    choice: &str,
    explicit_name: Option<&str>,
) -> AppResult<(String, String)> {
    let normalized = crate::util::normalize_title(&conflict.local_skill);
    let local_skill = index
        .skills
        .iter()
        .find(|skill| crate::util::normalize_title(&skill.name) == normalized);
    let remote_variants: BTreeSet<&str> = conflict
        .revisions
        .iter()
        .map(|revision| revision.variant.as_str())
        .collect();
    match choice {
        "history" | "variant" => {
            if remote_variants.len() > 1 {
                return Err(AppError::Message(
                    "远端修订属于多个变体，请改用 separate".to_string(),
                ));
            }
        }
        _ => {}
    }
    match choice {
        "history" => {
            let name = explicit_name.unwrap_or("general").to_string();
            let exists = local_skill
                .is_some_and(|skill| skill.variants.iter().any(|variant| variant.name == name));
            if !exists {
                return Err(AppError::Message(format!(
                    "本机同名 Skill 没有变体 {name}，history 的目标变体必须已存在"
                )));
            }
            Ok((choice.to_string(), name))
        }
        "variant" => {
            let remote_variant = remote_variants.iter().next().copied().unwrap_or("general");
            if let Some(explicit) = explicit_name {
                let exists = local_skill.is_some_and(|skill| {
                    skill
                        .variants
                        .iter()
                        .any(|variant| variant.name == explicit)
                });
                if exists {
                    return Err(AppError::Message(format!(
                        "变体 {explicit} 在本机同名 Skill 中已存在"
                    )));
                }
                Ok((choice.to_string(), explicit.to_string()))
            } else {
                let mut candidate = remote_variant.to_string();
                let mut counter = 2;
                while local_skill.is_some_and(|skill| {
                    skill
                        .variants
                        .iter()
                        .any(|variant| variant.name == candidate)
                }) {
                    candidate = format!("{remote_variant}-{counter}");
                    counter += 1;
                }
                Ok((choice.to_string(), candidate))
            }
        }
        "separate" => {
            if let Some(explicit) = explicit_name {
                let taken = index.skills.iter().any(|skill| {
                    crate::util::normalize_title(&skill.name)
                        == crate::util::normalize_title(explicit)
                });
                if taken {
                    return Err(AppError::Message(format!("Skill 名称 {explicit} 已存在")));
                }
                Ok((choice.to_string(), explicit.to_string()))
            } else {
                let base = format!("{}-2", conflict.local_skill);
                let mut candidate = base.clone();
                let mut counter = 3;
                while index.skills.iter().any(|skill| {
                    crate::util::normalize_title(&skill.name)
                        == crate::util::normalize_title(&candidate)
                }) {
                    candidate = format!("{}-{}", conflict.local_skill, counter);
                    counter += 1;
                }
                Ok((choice.to_string(), candidate))
            }
        }
        _ => Err(AppError::Message(format!(
            "--decide 选择必须是 history、variant 或 separate：{choice}"
        ))),
    }
}

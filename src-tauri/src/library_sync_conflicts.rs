//! 同步冲突的统一视图与解决：列出、查看并解决元数据冲突（#29）。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{check_isolation_containment, library_initialized, LegacyLocations},
    library_sync_meta::{apply_remote_item, clock_join, MetaItem, MetaStamp, MetadataConflict},
};
use chrono::SecondsFormat;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictSideView {
    pub device: String,
    pub value: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stamp_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncConflictView {
    pub id: String,
    pub category: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
    pub local: ConflictSideView,
    pub remote: Vec<ConflictSideView>,
    pub detected_at: String,
    pub resolutions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncConflictList {
    pub conflict_count: usize,
    pub conflicts: Vec<SyncConflictView>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncConflictResolved {
    pub id: String,
    pub resolution: String,
    pub value: Value,
    pub applied_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ConflictResolution {
    Local,
    Remote(Option<String>),
    Keep,
    Delete,
    Decide(String),
}

fn conflict_id(conflict: &MetadataConflict) -> String {
    if conflict.id.is_empty() {
        conflict.key.clone()
    } else {
        conflict.id.clone()
    }
}

fn conflict_category(conflict: &MetadataConflict) -> String {
    if conflict.category.is_empty() {
        "modify".to_string()
    } else {
        conflict.category.clone()
    }
}

fn conflict_resolutions(conflict: &MetadataConflict) -> Vec<String> {
    if !conflict.resolutions.is_empty() {
        return conflict.resolutions.clone();
    }
    if conflict_category(conflict) == "deleteModify" {
        vec!["keep".to_string(), "delete".to_string()]
    } else {
        vec!["local".to_string(), "remote".to_string()]
    }
}

fn remote_sides(conflict: &MetadataConflict) -> Vec<ConflictSideView> {
    if conflict.candidates.is_empty() {
        return vec![ConflictSideView {
            device: conflict.remote_device.clone(),
            value: conflict.remote_value.clone(),
            stamp_at: Some(conflict.remote_stamp_at.clone()),
        }];
    }
    conflict
        .candidates
        .iter()
        .map(|candidate| ConflictSideView {
            device: candidate.device.clone(),
            value: candidate.value.clone(),
            stamp_at: Some(candidate.stamp_at.clone()),
        })
        .collect()
}

fn metadata_view(conflict: &MetadataConflict, device_id: &str) -> SyncConflictView {
    SyncConflictView {
        id: conflict_id(conflict),
        category: conflict_category(conflict),
        kind: conflict.kind.clone(),
        key: Some(conflict.key.clone()),
        skill: None,
        local: ConflictSideView {
            device: device_id.to_string(),
            value: conflict.local_value.clone(),
            stamp_at: None,
        },
        remote: remote_sides(conflict),
        detected_at: conflict.detected_at.clone(),
        resolutions: conflict_resolutions(conflict),
    }
}

fn guard(loc: &LegacyLocations) -> AppResult<()> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    Ok(())
}

/// 列出当前同步冲突；离线计算，不连接远端。
pub(crate) fn list_conflicts(loc: &LegacyLocations) -> AppResult<SyncConflictList> {
    guard(loc)?;
    let Some(state) = crate::library_sync::load_state(loc)? else {
        return Ok(SyncConflictList {
            conflict_count: 0,
            conflicts: Vec::new(),
        });
    };
    let mut conflicts = state
        .metadata_conflicts
        .iter()
        .map(|conflict| metadata_view(conflict, &state.device_id))
        .collect::<Vec<_>>();
    // 同名冲突：按 id 归并（同一修订集合可能来自多台设备）。
    let mut by_id: BTreeMap<String, SyncConflictView> = BTreeMap::new();
    for conflict in &state.same_name_conflicts {
        let id = if conflict.id.is_empty() {
            continue;
        } else {
            conflict.id.clone()
        };
        let revisions: Vec<Value> = conflict
            .revisions
            .iter()
            .map(|revision| {
                serde_json::json!({
                    "revision": revision.revision,
                    "variant": revision.variant,
                    "version": revision.version,
                })
            })
            .collect();
        by_id
            .entry(id.clone())
            .and_modify(|view| {
                if !view
                    .remote
                    .iter()
                    .any(|side| side.device == conflict.device_id)
                {
                    view.remote.push(ConflictSideView {
                        device: conflict.device_id.clone(),
                        value: serde_json::json!({
                            "skill": conflict.skill,
                            "revisions": revisions,
                        }),
                        stamp_at: None,
                    });
                }
            })
            .or_insert_with(|| SyncConflictView {
                id: id.clone(),
                category: "sameName".to_string(),
                kind: "sameName".to_string(),
                key: None,
                skill: Some(conflict.local_skill.clone()),
                local: ConflictSideView {
                    device: state.device_id.clone(),
                    value: serde_json::json!({"skill": conflict.local_skill}),
                    stamp_at: None,
                },
                remote: vec![ConflictSideView {
                    device: conflict.device_id.clone(),
                    value: serde_json::json!({
                        "skill": conflict.skill,
                        "revisions": revisions,
                    }),
                    stamp_at: None,
                }],
                detected_at: conflict.detected_at.clone(),
                resolutions: if conflict.resolutions.is_empty() {
                    vec![
                        "history".to_string(),
                        "variant".to_string(),
                        "separate".to_string(),
                    ]
                } else {
                    conflict.resolutions.clone()
                },
            });
    }
    conflicts.extend(by_id.into_values());
    Ok(SyncConflictList {
        conflict_count: conflicts.len(),
        conflicts,
    })
}

/// 单个冲突详情；未知 id 报错。
pub(crate) fn conflict_detail(loc: &LegacyLocations, id: &str) -> AppResult<SyncConflictView> {
    let list = list_conflicts(loc)?;
    list.conflicts
        .into_iter()
        .find(|conflict| conflict.id == id)
        .ok_or_else(|| AppError::Message(format!("找不到冲突 {id}")))
}

/// 解决一个元数据冲突：离线可用，不连接远端；任何拒绝都是零写入。
pub(crate) fn resolve_conflict(
    loc: &LegacyLocations,
    id: &str,
    resolution: ConflictResolution,
) -> AppResult<SyncConflictResolved> {
    guard(loc)?;
    let _lock_file = crate::library_sync::lock_library_sync(loc)?;
    let mut state = crate::library_sync::load_state(loc)?.ok_or_else(|| {
        AppError::Message(
            "新版同步未配置：缺少 endpoint、bucket、访问密钥、私有访问密钥".to_string(),
        )
    })?;
    // 同名冲突只能用 --decide；决定写入 meta_base，下次同步两端执行。
    if let Some(sn_position) = state
        .same_name_conflicts
        .iter()
        .position(|conflict| conflict.id == id && !id.is_empty())
    {
        return resolve_same_name(loc, state, sn_position, id, resolution);
    }
    let Some(position) = state
        .metadata_conflicts
        .iter()
        .position(|conflict| conflict_id(conflict) == id)
    else {
        return Err(AppError::Message(format!("找不到冲突 {id}")));
    };
    let conflict = state.metadata_conflicts[position].clone();
    let category = conflict_category(&conflict);
    let resolutions = conflict_resolutions(&conflict);

    if matches!(resolution, ConflictResolution::Decide(_)) {
        return Err(AppError::Message("该冲突不支持 --decide".to_string()));
    }
    let required = match resolution {
        ConflictResolution::Local => "local",
        ConflictResolution::Remote(_) => "remote",
        ConflictResolution::Keep => "keep",
        ConflictResolution::Delete => "delete",
        ConflictResolution::Decide(_) => unreachable!(),
    };
    if !resolutions.iter().any(|option| option == required) {
        let message = if category == "deleteModify" {
            "该冲突只能用 --keep 或 --delete"
        } else {
            "该冲突只能用 --local 或 --remote"
        };
        return Err(AppError::Message(message.to_string()));
    }

    // Skill 删改冲突走删除记录的专用解决路径（DESIGN §3）。
    if conflict.kind == "skillTombstone" {
        if !matches!(
            resolution,
            ConflictResolution::Keep | ConflictResolution::Delete
        ) {
            return Err(AppError::Message(
                "该冲突只能用 --keep 或 --delete".to_string(),
            ));
        }
        let keep = matches!(resolution, ConflictResolution::Keep);
        let value =
            crate::library_deletions::resolve_tombstone_conflict(loc, &mut state, &conflict, keep)?;
        state.metadata_conflicts.remove(position);
        crate::library_sync::save_state(loc, &state)?;
        let now = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        return Ok(SyncConflictResolved {
            id: id.to_string(),
            resolution: if keep { "keep" } else { "delete" }.to_string(),
            value,
            applied_at: now,
            choice: None,
            name: None,
            effective: None,
        });
    }

    let resolution_name;
    let value = match &resolution {
        ConflictResolution::Local => {
            resolution_name = "local";
            conflict.local_value.clone()
        }
        ConflictResolution::Remote(device) => {
            resolution_name = "remote";
            let sides = remote_sides(&conflict);
            let mut distinct: Vec<Value> = Vec::new();
            for side in &sides {
                if !distinct.contains(&side.value) {
                    distinct.push(side.value.clone());
                }
            }
            match device {
                Some(device) => {
                    let matches: Vec<&ConflictSideView> = sides
                        .iter()
                        .filter(|side| {
                            side.device == *device || side.device.starts_with(device.as_str())
                        })
                        .collect();
                    match matches.len() {
                        1 => matches[0].value.clone(),
                        0 => {
                            return Err(AppError::Message(format!(
                                "冲突 {id} 没有来自设备 {device} 的候选值"
                            )))
                        }
                        _ => {
                            return Err(AppError::Message(format!(
                                "设备前缀 {device} 不唯一，请给出更长的设备 id"
                            )))
                        }
                    }
                }
                None => {
                    if distinct.len() > 1 {
                        return Err(AppError::Message(
                            "多个远端候选值不同，请用 --remote <设备> 指定设备 id".to_string(),
                        ));
                    }
                    distinct
                        .into_iter()
                        .next()
                        .ok_or_else(|| AppError::Message(format!("冲突 {id} 没有远端候选值")))?
                }
            }
        }
        ConflictResolution::Keep => {
            resolution_name = "keep";
            // 保留非空一侧：本机非空用本机；否则用唯一的非空远端候选。
            if !conflict.local_value.is_null() {
                conflict.local_value.clone()
            } else {
                let sides = remote_sides(&conflict);
                let mut distinct: Vec<Value> = Vec::new();
                for side in &sides {
                    if !side.value.is_null() && !distinct.contains(&side.value) {
                        distinct.push(side.value.clone());
                    }
                }
                if distinct.len() > 1 {
                    return Err(AppError::Message(
                        "多个远端候选值不同，请用 --remote <设备> 指定设备 id".to_string(),
                    ));
                }
                distinct
                    .into_iter()
                    .next()
                    .ok_or_else(|| AppError::Message(format!("冲突 {id} 没有非空的候选值")))?
            }
        }
        ConflictResolution::Delete => {
            resolution_name = "delete";
            Value::Null
        }
        ConflictResolution::Decide(_) => unreachable!(),
    };

    let now = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    // 选定值与本机值不同才应用；拒绝应用时零写入。
    if value != conflict.local_value {
        let mut index = crate::library_revisions::read_index(loc)?;
        match apply_remote_item(loc, &mut index, &conflict.key, &value) {
            Ok(changed) => {
                if changed {
                    crate::library_revisions::sort_index(&mut index);
                    crate::library_revisions::write_index_atomic(
                        &loc.data_dir.join("library"),
                        &index,
                    )?;
                }
            }
            Err(reason) => {
                return Err(AppError::Message(format!("无法应用远端值：{reason}")));
            }
        }
    }

    let mut clock = clock_join(
        std::iter::once(&conflict.local_clock)
            .chain(conflict.candidates.iter().map(|candidate| &candidate.clock)),
    );
    *clock.entry(state.device_id.clone()).or_insert(0) += 1;
    state.meta_base.insert(
        conflict.key.clone(),
        MetaItem {
            value: value.clone(),
            stamp: MetaStamp {
                at: now.clone(),
                device: state.device_id.clone(),
            },
            clock,
        },
    );
    state.metadata_conflicts.remove(position);
    crate::library_sync::save_state(loc, &state)?;

    Ok(SyncConflictResolved {
        id: id.to_string(),
        resolution: resolution_name.to_string(),
        value,
        applied_at: now,
        choice: None,
        name: None,
        effective: None,
    })
}

/// 同名冲突的 --decide 解决：校验零写入；决定写入 meta_base，冲突移除，下次同步生效。
fn resolve_same_name(
    loc: &LegacyLocations,
    mut state: crate::library_sync::LibrarySyncState,
    position: usize,
    id: &str,
    resolution: ConflictResolution,
) -> AppResult<SyncConflictResolved> {
    let ConflictResolution::Decide(decision) = &resolution else {
        return Err(AppError::Message(
            "同名冲突只能用 --decide <history|variant|separate>[:<名称>]".to_string(),
        ));
    };
    let (choice, explicit) = match decision.split_once(':') {
        Some((choice, name)) => (choice, Some(name)),
        None => (decision.as_str(), None),
    };
    let conflict = state.same_name_conflicts[position].clone();
    let index = crate::library_revisions::read_index(loc)?;
    let (choice, name) =
        crate::library_samename::validate_decision(&index, &conflict, choice, explicit)?;
    let mut revisions: Vec<String> = conflict
        .revisions
        .iter()
        .map(|revision| revision.revision.clone())
        .collect();
    revisions.sort();
    let value = serde_json::json!({
        "skill": conflict.skill,
        "revisions": revisions,
        "choice": choice,
        "name": name,
    });
    let now = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut clock = BTreeMap::new();
    clock.insert(state.device_id.clone(), 1u64);
    state.meta_base.insert(
        id.to_string(),
        MetaItem {
            value: value.clone(),
            stamp: MetaStamp {
                at: now.clone(),
                device: state.device_id.clone(),
            },
            clock,
        },
    );
    state
        .same_name_conflicts
        .retain(|conflict| conflict.id != id);
    crate::library_sync::save_state(loc, &state)?;
    Ok(SyncConflictResolved {
        id: id.to_string(),
        resolution: "decide".to_string(),
        value,
        applied_at: now,
        choice: Some(choice),
        name: Some(name),
        effective: Some("nextSync".to_string()),
    })
}

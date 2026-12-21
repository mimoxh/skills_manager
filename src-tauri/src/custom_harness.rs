use crate::{
    error::{AppError, AppResult},
    models::{AgentProfile, AgentType},
    util::{expand_user_path, normalize_title},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HarnessVerificationRecord {
    pub harness_id: String,
    pub skill: Option<String>,
    pub result: String,
    pub method: String,
    pub note: Option<String>,
    pub recorded_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HarnessVerification {
    pub harness_id: String,
    pub harness_name: String,
    pub skills_path: String,
    pub mcp_config_path: Option<String>,
    pub skill: Option<String>,
    pub steps: Vec<String>,
    pub records: Vec<HarnessVerificationRecord>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerificationFile {
    version: u32,
    #[serde(default)]
    records: Vec<HarnessVerificationRecord>,
}

fn lexical_path_key(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    let trimmed = if trimmed.is_empty() { "/" } else { trimmed };
    if cfg!(windows) {
        trimmed.to_lowercase()
    } else {
        trimmed.to_string()
    }
}

fn same_skills_path(left: &str, right: &str) -> bool {
    let left_path = Path::new(left);
    let right_path = Path::new(right);
    if left_path.exists() && right_path.exists() {
        if let (Ok(left), Ok(right)) = (left_path.canonicalize(), right_path.canonicalize()) {
            return left == right;
        }
    }
    lexical_path_key(left) == lexical_path_key(right)
}

/// 检测到的 Harness 是否就是某个已保存的 Harness：同类型且指向同一技能目录（写法可以不同）。
pub(crate) fn is_already_saved<'a>(
    detected: &AgentProfile,
    saved: impl IntoIterator<Item = &'a AgentProfile>,
) -> bool {
    saved.into_iter().any(|agent| {
        agent.agent_type == detected.agent_type
            && same_skills_path(&agent.skills_path, &detected.skills_path)
    })
}

fn mcp_format_extensions(format: &str) -> &'static [&'static str] {
    match format {
        "codex" => &["toml"],
        "opencode" => &["json", "jsonc"],
        _ => &["json"],
    }
}

/// 校验并规范化自定义 Harness；预设类型不经过这里，保持既有行为。
pub fn validate_and_normalize(
    profile: &mut AgentProfile,
    existing_agents: &[AgentProfile],
) -> AppResult<()> {
    if profile.agent_type != AgentType::Custom {
        return Ok(());
    }
    profile.name = profile.name.trim().to_string();
    if profile.name.is_empty() {
        return Err(AppError::Message("自定义 Harness 需要名称".to_string()));
    }
    profile.skills_path = expand_user_path(&profile.skills_path);
    if profile.skills_path.is_empty() {
        return Err(AppError::Message("自定义 Harness 需要技能目录".to_string()));
    }
    if let Some(existing) = existing_agents.iter().find(|existing| {
        existing.id != profile.id && same_skills_path(&existing.skills_path, &profile.skills_path)
    }) {
        return Err(AppError::Message(format!(
            "技能目录与已有 Harness「{}」重复：{}",
            existing.name, existing.skills_path
        )));
    }

    let mut config = profile
        .adapter_config
        .take()
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    let mcp_path = config
        .get("mcpConfigPath")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    let mcp_format = config
        .get("mcpFormat")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    config.remove("mcpConfigPath");
    config.remove("mcpFormat");
    match (mcp_path.is_empty(), mcp_format.is_empty()) {
        (true, true) => {}
        (false, false) => {
            if !matches!(
                mcp_format.as_str(),
                "generic" | "claude" | "codex" | "opencode" | "trae"
            ) {
                return Err(AppError::Message(format!(
                    "不支持的 MCP 格式：{}（可选 generic、claude、codex、opencode、trae）",
                    mcp_format
                )));
            }
            crate::mcp_adapter::resolve_custom_config_path(
                &mcp_path,
                mcp_format_extensions(&mcp_format),
            )?;
            config.insert("mcpConfigPath".into(), mcp_path.into());
            config.insert("mcpFormat".into(), mcp_format.into());
        }
        _ => {
            return Err(AppError::Message(
                "MCP 配置路径和格式需要同时填写".to_string(),
            ))
        }
    }
    profile.adapter_config = if config.is_empty() {
        None
    } else {
        Some(serde_json::Value::Object(config))
    };
    Ok(())
}

fn mismatched_mcp_file(path: &Path, format: &str, reason: &str) -> AppError {
    AppError::Message(format!(
        "MCP 配置文件 {} {}，与格式 {} 不符，未写入",
        path.display(),
        reason,
        format
    ))
}

fn foreign_mcp_format_error(path: &Path, format: &str, key: &str, foreign: &str) -> AppError {
    AppError::Message(format!(
        "MCP 配置文件 {} 内容看起来是 {} 格式（含 {}），与所选格式 {} 不符，未写入",
        path.display(),
        foreign,
        key,
        format
    ))
}

/// 写入前检查自定义 Harness 的 MCP 文件内容是否与所选格式相符；空文件或不存在可写入。
pub fn check_mcp_file_matches_format(agent: &AgentProfile) -> AppResult<()> {
    if agent.agent_type != AgentType::Custom {
        return Ok(());
    }
    let Some(config) = agent.adapter_config.as_ref() else {
        return Ok(());
    };
    let format = config
        .get("mcpFormat")
        .and_then(|value| value.as_str())
        .unwrap_or_default();
    let configured_path = config
        .get("mcpConfigPath")
        .and_then(|value| value.as_str())
        .unwrap_or_default();
    if format.is_empty() || configured_path.trim().is_empty() {
        return Ok(());
    }
    let Some(path) = crate::mcp_adapter::resolve_custom_config_path(
        configured_path,
        mcp_format_extensions(format),
    )?
    else {
        return Ok(());
    };
    if !path.exists() || fs::read_to_string(&path)?.trim().is_empty() {
        return Ok(());
    }

    let (own_key, foreign_keys, syntax) = match format {
        "codex" => (
            "mcp_servers",
            [("mcpServers", "generic/claude/trae"), ("mcp", "opencode")].as_slice(),
            "TOML",
        ),
        "opencode" => (
            "mcp",
            [
                ("mcpServers", "generic/claude/trae"),
                ("mcp_servers", "codex"),
            ]
            .as_slice(),
            "JSON",
        ),
        _ => (
            "mcpServers",
            [("mcp", "opencode"), ("mcp_servers", "codex")].as_slice(),
            "JSON",
        ),
    };

    if format == "codex" {
        let text = fs::read_to_string(&path)?;
        let root: toml::Value = toml::from_str(&text)
            .map_err(|_| mismatched_mcp_file(&path, format, &format!("不是有效的 {syntax}")))?;
        let Some(table) = root.as_table() else {
            return Err(mismatched_mcp_file(&path, format, "根节点不是表"));
        };
        if let Some(section) = table.get(own_key) {
            if !section.is_table() {
                return Err(mismatched_mcp_file(
                    &path,
                    format,
                    &format!("服务段 {own_key} 不是表"),
                ));
            }
        } else {
            for (key, foreign) in foreign_keys {
                if table.contains_key(*key) {
                    return Err(foreign_mcp_format_error(&path, format, key, foreign));
                }
            }
        }
        return Ok(());
    }

    let root = crate::mcp_adapter::read_json_file(&path)
        .map_err(|_| mismatched_mcp_file(&path, format, &format!("不是有效的 {syntax}")))?;
    let Some(object) = root.as_object() else {
        return Err(mismatched_mcp_file(&path, format, "根节点不是对象"));
    };
    if let Some(section) = object.get(own_key) {
        if !section.is_object() {
            return Err(mismatched_mcp_file(
                &path,
                format,
                &format!("服务段 {own_key} 不是对象"),
            ));
        }
    } else {
        for (key, foreign) in foreign_keys {
            if object.contains_key(*key) {
                return Err(foreign_mcp_format_error(&path, format, key, foreign));
            }
        }
    }
    Ok(())
}

fn records_path(data_dir: &Path) -> PathBuf {
    data_dir.join("harness-verifications.json")
}

fn read_records(data_dir: &Path) -> AppResult<Vec<HarnessVerificationRecord>> {
    let path = records_path(data_dir);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(&path)?;
    let file: VerificationFile = serde_json::from_str(&text)?;
    let mut records = file.records;
    records.sort_by(|a, b| b.recorded_at.cmp(&a.recorded_at));
    Ok(records)
}

fn write_records(data_dir: &Path, records: &[HarnessVerificationRecord]) -> AppResult<()> {
    fs::create_dir_all(data_dir)?;
    let path = records_path(data_dir);
    let file = VerificationFile {
        version: 1,
        records: records.to_vec(),
    };
    let text = serde_json::to_string_pretty(&file)?;
    let temp = path.with_file_name(format!(
        ".harness-verifications.{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    fs::write(&temp, text)?;
    if let Err(error) = fs::rename(&temp, &path) {
        let _ = fs::remove_file(&temp);
        return Err(error.into());
    }
    Ok(())
}

fn require_custom(agent: &AgentProfile) -> AppResult<()> {
    if agent.agent_type != AgentType::Custom {
        return Err(AppError::Message(
            "人工验收只支持自定义 Harness".to_string(),
        ));
    }
    Ok(())
}

fn installed_skill_title(
    agent: &AgentProfile,
    installed_titles: &[String],
    skill: Option<&str>,
) -> AppResult<Option<String>> {
    let Some(skill) = skill.filter(|value| !value.trim().is_empty()) else {
        return Ok(None);
    };
    let normalized = normalize_title(skill);
    installed_titles
        .iter()
        .find(|title| normalize_title(title) == normalized)
        .cloned()
        .map(Some)
        .ok_or_else(|| {
            AppError::Message(format!(
                "技能 {skill} 未安装到 {}，无法记录验收",
                agent.name
            ))
        })
}

fn steps_for(agent: &AgentProfile, skill: Option<&str>) -> Vec<String> {
    let skill = skill.unwrap_or("要验收的技能");
    let mcp_config_path = agent
        .adapter_config
        .as_ref()
        .and_then(|config| config.get("mcpConfigPath"))
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty());
    let mut steps = vec![
        format!(
            "确认技能目录 {} 中有 {}（含 SKILL.md）。",
            agent.skills_path, skill
        ),
        format!("重启或刷新 {}，让它重新加载技能目录。", agent.name),
        format!(
            "在 {} 中确认 {} 出现在可用技能里，并能按说明触发。",
            agent.name, skill
        ),
    ];
    if let Some(path) = mcp_config_path {
        steps.push(format!(
            "确认 MCP 配置 {} 中由本程序写入的服务在 {} 中可见。",
            path, agent.name
        ));
    }
    let skill_arg = if skill == "要验收的技能" {
        " [--skill <skill>]".to_string()
    } else {
        format!(" --skill {skill}")
    };
    steps.push(format!(
        "记录结果：skills-manager verify-harness {}{} --result passed|failed [--note <说明>]",
        agent.id, skill_arg
    ));
    steps
}

fn build_verification(
    agent: &AgentProfile,
    installed_titles: &[String],
    skill: Option<&str>,
    data_dir: &Path,
) -> AppResult<HarnessVerification> {
    require_custom(agent)?;
    let skill = installed_skill_title(agent, installed_titles, skill)?;
    let records = read_records(data_dir)?
        .into_iter()
        .filter(|record| record.harness_id == agent.id)
        .filter(|record| skill.is_none() || record.skill.as_deref() == skill.as_deref())
        .collect();
    let mcp_config_path = agent
        .adapter_config
        .as_ref()
        .and_then(|config| config.get("mcpConfigPath"))
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .map(ToString::to_string);
    Ok(HarnessVerification {
        harness_id: agent.id.clone(),
        harness_name: agent.name.clone(),
        skills_path: agent.skills_path.clone(),
        mcp_config_path,
        skill: skill.clone(),
        steps: steps_for(agent, skill.as_deref()),
        records,
    })
}

pub fn harness_verification(
    agent: &AgentProfile,
    installed_titles: &[String],
    skill: Option<&str>,
    data_dir: &Path,
) -> AppResult<HarnessVerification> {
    build_verification(agent, installed_titles, skill, data_dir)
}

pub fn record_harness_verification(
    agent: &AgentProfile,
    installed_titles: &[String],
    skill: Option<&str>,
    result: &str,
    note: Option<String>,
    data_dir: &Path,
) -> AppResult<HarnessVerification> {
    if !matches!(result, "passed" | "failed") {
        return Err(AppError::Message(
            "--result 只接受 passed 或 failed".to_string(),
        ));
    }
    require_custom(agent)?;
    let skill = installed_skill_title(agent, installed_titles, skill)?;
    let mut records = read_records(data_dir)?;
    records.push(HarnessVerificationRecord {
        harness_id: agent.id.clone(),
        skill: skill.clone(),
        result: result.to_string(),
        method: "manual".to_string(),
        note: note.filter(|value| !value.trim().is_empty()),
        recorded_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    });
    write_records(data_dir, &records)?;
    build_verification(agent, installed_titles, skill.as_deref(), data_dir)
}

pub fn remove_harness_verifications(data_dir: &Path, harness_id: &str) -> AppResult<()> {
    let path = records_path(data_dir);
    if !path.exists() {
        return Ok(());
    }
    let records = read_records(data_dir)?
        .into_iter()
        .filter(|record| record.harness_id != harness_id)
        .collect::<Vec<_>>();
    write_records(data_dir, &records)
}

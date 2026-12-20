use crate::{
    error::{AppError, AppResult},
    models::{AgentProfile, AgentType},
    util::normalize_title,
};
use serde::{Deserialize, Serialize};
use std::{fs, path::{Path, PathBuf}};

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
        format!("确认技能目录 {} 中有 {}（含 SKILL.md）。", agent.skills_path, skill),
        format!("重启或刷新 {}，让它重新加载技能目录。", agent.name),
        format!("在 {} 中确认 {} 出现在可用技能里，并能按说明触发。", agent.name, skill),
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
    let skill = installed_skill_title(agent, installed_titles, skill)?;
    require_custom(agent)?;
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

use crate::{
    error::{AppError, AppResult},
    models::{AgentProfile, AgentType},
    util::{effective_supports_universal, program_skills_path},
};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub trait AgentAdapter {
    fn detect(&self) -> Vec<AgentProfile>;
    fn validate(&self, profile: &AgentProfile) -> AppResult<()>;
    fn uninstall(&self, skill_id: &str, profile: &AgentProfile) -> AppResult<Option<PathBuf>>;
}

#[derive(Clone)]
pub struct DirectoryAdapter {
    agent_type: AgentType,
}

impl DirectoryAdapter {
    pub fn new(agent_type: AgentType) -> Self {
        Self { agent_type }
    }

    #[cfg(test)]
    fn detect_claude_cowork_profiles(session_root: &Path) -> Vec<AgentProfile> {
        crate::harness::detect_claude_cowork_profiles(session_root).unwrap_or_default()
    }
}

#[cfg(test)]
fn safe_path_segment(value: &str) -> String {
    value
        .chars()
        .map(|ch| match ch {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            _ if ch.is_control() => '_',
            _ => ch,
        })
        .collect()
}

impl AgentAdapter for DirectoryAdapter {
    fn detect(&self) -> Vec<AgentProfile> {
        if self.agent_type == AgentType::Universal {
            let Some(path) = program_skills_path().ok().filter(|path| path.exists()) else {
                return Vec::new();
            };
            let path_str = path.to_string_lossy().to_string();
            return vec![AgentProfile {
                id: format!("universal:{}", path_str),
                name: "Skills Manager 中枢".to_string(),
                agent_type: AgentType::Universal,
                skills_path: path_str.clone(),
                adapter_config: None,
                user_tags: Vec::new(),
                supports_universal: effective_supports_universal(true, &path_str, false),
            }];
        }
        if self.agent_type == AgentType::Custom {
            return Vec::new();
        }
        crate::harness::location_for(&self.agent_type)
            .map(|location| crate::harness::detect(&location).profiles)
            .unwrap_or_default()
    }

    fn validate(&self, profile: &AgentProfile) -> AppResult<()> {
        if profile.skills_path.trim().is_empty() {
            return Err(AppError::Message(
                "Agent skillsPath is required".to_string(),
            ));
        }
        if let Some(reason) = crate::harness::read_only_reason(&profile.agent_type) {
            return Err(AppError::Message(format!("{}：{reason}", profile.name)));
        }
        // 预览不建目录。
        if !crate::change_gate::in_shadow() {
            fs::create_dir_all(&profile.skills_path)?;
        }
        Ok(())
    }

    fn uninstall(
        &self,
        skill_id: &str,
        profile: &AgentProfile,
    ) -> AppResult<Option<PathBuf>> {
        if let Some(reason) = crate::harness::read_only_reason(&profile.agent_type) {
            return Err(AppError::Message(format!("{}：{reason}", profile.name)));
        }
        let target = Path::new(&profile.skills_path).join(skill_id);
        if !target.exists() && fs::symlink_metadata(&target).is_err() {
            return Ok(None);
        }
        crate::hash::remove_dir_or_symlink(&target)?;
        Ok(None)
    }
}

pub fn adapter_for(profile: &AgentProfile) -> DirectoryAdapter {
    DirectoryAdapter::new(profile.agent_type.clone())
}

/// 内置 Agent 类型的默认 Skills 目录（用于新增未检测到的 Agent）。
/// `Custom` 与 `ClaudeCowork` 没有可推断的默认目录，返回 `None`。
pub fn default_skills_path(agent_type: &AgentType) -> Option<PathBuf> {
    if agent_type == &AgentType::Universal {
        return program_skills_path().ok();
    }
    if matches!(agent_type, AgentType::Custom | AgentType::Shared) {
        return None;
    }
    crate::harness::location_for(agent_type)
        .and_then(|location| crate::harness::own_skills_path(&location))
}

pub fn built_in_adapters() -> Vec<DirectoryAdapter> {
    std::iter::once(AgentType::Universal)
        .chain(crate::harness::PRESET_TYPES)
        .map(DirectoryAdapter::new)
        .collect()
}

/// Check if a profile represents a Cherry Studio agent.
pub fn is_cherry_studio(profile: &AgentProfile) -> bool {
    profile.agent_type == AgentType::CherryStudio
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_path_segment_replaces_windows_reserved_chars() {
        assert_eq!(safe_path_segment("custom:C:\\skills"), "custom_C__skills");
    }

    #[test]
    fn detects_claude_cowork_plugin_package() {
        let root = tempfile::tempdir().unwrap();
        let plugin_root = root
            .path()
            .join("skills-plugin")
            .join("00000000-0000-4000-8000-000000000001")
            .join("44b558d3-efb7-4a3f-94f2-b659b67adebd");
        fs::create_dir_all(plugin_root.join(".claude-plugin")).unwrap();
        fs::create_dir_all(plugin_root.join("skills")).unwrap();
        fs::write(plugin_root.join(".claude-plugin").join("plugin.json"), "{}").unwrap();
        fs::write(plugin_root.join("manifest.json"), r#"{"skills":[]}"#).unwrap();

        let profiles = DirectoryAdapter::detect_claude_cowork_profiles(root.path());

        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].agent_type, AgentType::ClaudeCowork);
        assert_eq!(profiles[0].name, "Claude Desktop Cowork");
        assert_eq!(
            profiles[0].skills_path,
            plugin_root.join("skills").to_string_lossy()
        );
        let config = profiles[0].adapter_config.as_ref().unwrap();
        assert_eq!(
            config.get("pluginRoot").and_then(|value| value.as_str()),
            Some(plugin_root.to_string_lossy().as_ref())
        );
        assert_eq!(
            config.get("manifestPath").and_then(|value| value.as_str()),
            Some(plugin_root.join("manifest.json").to_string_lossy().as_ref())
        );
    }

    #[test]
    fn default_skills_path_covers_builtin_types() {
        let opencode = default_skills_path(&AgentType::OpenCode).unwrap();
        assert!(opencode.ends_with(Path::new("opencode").join("skills")));
        assert!(default_skills_path(&AgentType::Codex).is_some());
        assert!(default_skills_path(&AgentType::Custom).is_none());
        assert!(default_skills_path(&AgentType::ClaudeCowork).is_none());
    }
}
